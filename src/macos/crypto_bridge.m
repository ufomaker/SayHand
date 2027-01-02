#import <CommonCrypto/CommonCryptor.h>
#import <CommonCrypto/CommonDigest.h>
#import <CommonCrypto/CommonHMAC.h>
#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <Security/Security.h>
#import <SystemConfiguration/SystemConfiguration.h>
#import <errno.h>
#import <fcntl.h>
#import <limits.h>
#import <stdatomic.h>
#import <stdbool.h>
#import <stdint.h>
#import <stdlib.h>
#import <string.h>
#import <sys/file.h>
#import <sys/stat.h>
#import <unistd.h>

static const uint8_t SH_SEAL_MAGIC[4] = {'S', 'H', 'M', '1'};
static const size_t SH_KEY_LEN = 32;
static const size_t SH_IV_LEN = 16;
static const size_t SH_TAG_LEN = 32;
static const char *SH_KEYCHAIN_ACCOUNT = "master-key-v1";

static NSMutableDictionary<NSString *, NSData *> *g_key_cache = nil;
static NSMutableSet<NSString *> *g_ephemeral_services = nil;

static NSObject *sh_cache_lock(void) {
    static NSObject *lock = nil;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        lock = [[NSObject alloc] init];
        g_key_cache = [[NSMutableDictionary alloc] init];
        g_ephemeral_services = [[NSMutableSet alloc] init];
    });
    return lock;
}

static void sh_zero(void *ptr, size_t len) {
    if (ptr && len > 0) {
        (void)memset_s(ptr, len, 0, len);
    }
}

static void sh_copy_cstr(const char *src, char *buf, size_t cap) {
    if (!buf || cap == 0) {
        return;
    }
    if (!src) {
        buf[0] = '\0';
        return;
    }
    size_t n = strlen(src);
    if (n >= cap) {
        n = cap - 1;
    }
    memcpy(buf, src, n);
    buf[n] = '\0';
}

// ---------------------------------------------------------------------------
// CSPRNG & SHA-256
// ---------------------------------------------------------------------------

bool sh_random_bytes(uint8_t *buf, size_t len) {
    if (len == 0) {
        return true;
    }
    if (!buf) {
        return false;
    }
    return SecRandomCopyBytes(kSecRandomDefault, len, buf) == errSecSuccess;
}

void sh_sha256(const uint8_t *data, size_t len, uint8_t out[32]) {
    if (!out) {
        return;
    }
    static const uint8_t empty[1] = {0};
    CC_SHA256(len > 0 && data ? data : empty, (CC_LONG)len, out);
}

// ---------------------------------------------------------------------------
// ASN.1 DER helpers & RS256 verification via Security.framework
// ---------------------------------------------------------------------------

static void sh_der_append_len(NSMutableData *out, size_t len) {
    if (len < 0x80) {
        uint8_t b = (uint8_t)len;
        [out appendBytes:&b length:1];
    } else if (len <= 0xFF) {
        uint8_t hdr[2] = {0x81, (uint8_t)len};
        [out appendBytes:hdr length:2];
    } else if (len <= 0xFFFF) {
        uint8_t hdr[3] = {0x82, (uint8_t)((len >> 8) & 0xFF), (uint8_t)(len & 0xFF)};
        [out appendBytes:hdr length:3];
    } else {
        uint8_t hdr[4] = {0x83, (uint8_t)((len >> 16) & 0xFF), (uint8_t)((len >> 8) & 0xFF), (uint8_t)(len & 0xFF)};
        [out appendBytes:hdr length:4];
    }
}

static void sh_der_append_integer(NSMutableData *out, const uint8_t *bytes, size_t len) {
    while (len > 1 && bytes[0] == 0x00) {
        bytes++;
        len--;
    }
    BOOL need_pad = (len > 0 && (bytes[0] & 0x80) != 0);
    size_t body_len = len + (need_pad ? 1 : 0);
    uint8_t tag = 0x02;
    [out appendBytes:&tag length:1];
    sh_der_append_len(out, body_len);
    if (need_pad) {
        uint8_t zero = 0x00;
        [out appendBytes:&zero length:1];
    }
    if (len > 0) {
        [out appendBytes:bytes length:len];
    }
}

bool sh_rs256_verify(
    const uint8_t *mod_bytes,
    size_t mod_len,
    const uint8_t *exp_bytes,
    size_t exp_len,
    const uint8_t *data,
    size_t data_len,
    const uint8_t *sig,
    size_t sig_len
) {
    if (!mod_bytes || !exp_bytes || !sig || sig_len == 0) {
        return false;
    }
    if (mod_len < 256 || exp_len == 0 || exp_len > 8) {
        return false;
    }
    @autoreleasepool {
        NSMutableData *body = [[NSMutableData alloc] init];
        sh_der_append_integer(body, mod_bytes, mod_len);
        sh_der_append_integer(body, exp_bytes, exp_len);

        NSMutableData *der = [[NSMutableData alloc] init];
        uint8_t seq_tag = 0x30;
        [der appendBytes:&seq_tag length:1];
        sh_der_append_len(der, body.length);
        [der appendData:body];

        NSDictionary *attrs = @{
            (__bridge NSString *)kSecAttrKeyType: (__bridge NSString *)kSecAttrKeyTypeRSA,
            (__bridge NSString *)kSecAttrKeyClass: (__bridge NSString *)kSecAttrKeyClassPublic,
        };
        CFErrorRef err = NULL;
        SecKeyRef pub = SecKeyCreateWithData((__bridge CFDataRef)der, (__bridge CFDictionaryRef)attrs, &err);
        if (!pub) {
            if (err) CFRelease(err);
            return false;
        }
        static const uint8_t empty[1] = {0};
        NSData *msgData = [NSData dataWithBytes:(data_len > 0 && data ? data : empty) length:data_len];
        NSData *sigData = [NSData dataWithBytes:sig length:sig_len];
        Boolean ok = SecKeyVerifySignature(
            pub,
            kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256,
            (__bridge CFDataRef)msgData,
            (__bridge CFDataRef)sigData,
            &err
        );
        if (err) CFRelease(err);
        CFRelease(pub);
        return ok == true;
    }
}

// Parse PKCS#1 DER `SEQUENCE { INTEGER n, INTEGER e }` and strip leading zero bytes.
static bool sh_der_read_len(const uint8_t *buf, size_t total, size_t *pos, size_t *out_len) {
    if (*pos >= total) return false;
    uint8_t first = buf[(*pos)++];
    if ((first & 0x80) == 0) {
        *out_len = first;
        return (*pos + *out_len) <= total;
    }
    size_t nbytes = first & 0x7F;
    if (nbytes == 0 || nbytes > 4 || (*pos + nbytes) > total) return false;
    size_t len = 0;
    for (size_t i = 0; i < nbytes; i++) {
        len = (len << 8) | buf[(*pos)++];
    }
    *out_len = len;
    return (*pos + *out_len) <= total;
}

static bool sh_der_read_int(const uint8_t *buf, size_t total, size_t *pos, const uint8_t **out_ptr, size_t *out_len) {
    if (*pos >= total || buf[(*pos)++] != 0x02) return false;
    size_t len = 0;
    if (!sh_der_read_len(buf, total, pos, &len)) return false;
    const uint8_t *p = buf + *pos;
    *pos += len;
    while (len > 1 && p[0] == 0x00) {
        p++;
        len--;
    }
    *out_ptr = p;
    *out_len = len;
    return len > 0;
}

bool sh_rsa_generate_and_sign_test(
    const uint8_t *data,
    size_t data_len,
    uint8_t **out_mod,
    size_t *out_mod_len,
    uint8_t **out_exp,
    size_t *out_exp_len,
    uint8_t **out_sig,
    size_t *out_sig_len
) {
    if (!out_mod || !out_mod_len || !out_exp || !out_exp_len || !out_sig || !out_sig_len) {
        return false;
    }
    *out_mod = NULL; *out_mod_len = 0;
    *out_exp = NULL; *out_exp_len = 0;
    *out_sig = NULL; *out_sig_len = 0;

    @autoreleasepool {
        NSDictionary *attrs = @{
            (__bridge NSString *)kSecAttrKeyType: (__bridge NSString *)kSecAttrKeyTypeRSA,
            (__bridge NSString *)kSecAttrKeySizeInBits: @2048,
        };
        CFErrorRef err = NULL;
        SecKeyRef priv = SecKeyCreateRandomKey((__bridge CFDictionaryRef)attrs, &err);
        if (!priv) {
            if (err) CFRelease(err);
            return false;
        }
        SecKeyRef pub = SecKeyCopyPublicKey(priv);
        if (!pub) {
            CFRelease(priv);
            return false;
        }
        CFDataRef pubData = SecKeyCopyExternalRepresentation(pub, &err);
        if (!pubData) {
            if (err) CFRelease(err);
            CFRelease(pub);
            CFRelease(priv);
            return false;
        }
        const uint8_t *bytes = CFDataGetBytePtr(pubData);
        size_t total = (size_t)CFDataGetLength(pubData);
        size_t pos = 0, seq_len = 0;
        const uint8_t *n_ptr = NULL, *e_ptr = NULL;
        size_t n_len = 0, e_len = 0;
        bool parsed = (total > 4 && bytes[pos++] == 0x30)
            && sh_der_read_len(bytes, total, &pos, &seq_len)
            && sh_der_read_int(bytes, total, &pos, &n_ptr, &n_len)
            && sh_der_read_int(bytes, total, &pos, &e_ptr, &e_len);
        if (!parsed) {
            CFRelease(pubData);
            CFRelease(pub);
            CFRelease(priv);
            return false;
        }

        static const uint8_t empty[1] = {0};
        NSData *msg = [NSData dataWithBytes:(data_len > 0 && data ? data : empty) length:data_len];
        CFDataRef sigData = SecKeyCreateSignature(
            priv,
            kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256,
            (__bridge CFDataRef)msg,
            &err
        );
        if (!sigData) {
            if (err) CFRelease(err);
            CFRelease(pubData);
            CFRelease(pub);
            CFRelease(priv);
            return false;
        }
        size_t s_len = (size_t)CFDataGetLength(sigData);
        uint8_t *m_buf = (uint8_t *)malloc(n_len);
        uint8_t *e_buf = (uint8_t *)malloc(e_len);
        uint8_t *s_buf = (uint8_t *)malloc(s_len);
        if (!m_buf || !e_buf || !s_buf) {
            free(m_buf); free(e_buf); free(s_buf);
            CFRelease(sigData);
            CFRelease(pubData);
            CFRelease(pub);
            CFRelease(priv);
            return false;
        }
        memcpy(m_buf, n_ptr, n_len);
        memcpy(e_buf, e_ptr, e_len);
        memcpy(s_buf, CFDataGetBytePtr(sigData), s_len);
        *out_mod = m_buf; *out_mod_len = n_len;
        *out_exp = e_buf; *out_exp_len = e_len;
        *out_sig = s_buf; *out_sig_len = s_len;

        CFRelease(sigData);
        CFRelease(pubData);
        CFRelease(pub);
        CFRelease(priv);
        return true;
    }
}

// ---------------------------------------------------------------------------
// macOS Login Keychain + AES-256-CBC / HMAC-SHA256 (Encrypt-then-MAC)
// ---------------------------------------------------------------------------

bool sh_keychain_delete(const char *service_cstr) {
    if (!service_cstr || service_cstr[0] == '\0') {
        return false;
    }
    @autoreleasepool {
        NSString *service = [NSString stringWithUTF8String:service_cstr];
        if (!service) return false;
        @synchronized(sh_cache_lock()) {
            [g_key_cache removeObjectForKey:service];
            [g_ephemeral_services removeObject:service];
        }
        NSDictionary *query = @{
            (__bridge NSString *)kSecClass: (__bridge NSString *)kSecClassGenericPassword,
            (__bridge NSString *)kSecAttrService: service,
            (__bridge NSString *)kSecAttrAccount: [NSString stringWithUTF8String:SH_KEYCHAIN_ACCOUNT],
        };
        OSStatus st = SecItemDelete((__bridge CFDictionaryRef)query);
        return st == errSecSuccess || st == errSecItemNotFound;
    }
}

__attribute__((destructor))
static void sh_keychain_cleanup_ephemeral(void) {
    @autoreleasepool {
        NSArray<NSString *> *items = nil;
        @synchronized(sh_cache_lock()) {
            if (g_ephemeral_services.count > 0) {
                items = [g_ephemeral_services allObjects];
                [g_ephemeral_services removeAllObjects];
                for (NSString *svc in items) {
                    [g_key_cache removeObjectForKey:svc];
                }
            }
        }
        for (NSString *svc in items) {
            NSDictionary *query = @{
                (__bridge NSString *)kSecClass: (__bridge NSString *)kSecClassGenericPassword,
                (__bridge NSString *)kSecAttrService: svc,
                (__bridge NSString *)kSecAttrAccount: [NSString stringWithUTF8String:SH_KEYCHAIN_ACCOUNT],
            };
            (void)SecItemDelete((__bridge CFDictionaryRef)query);
        }
    }
}

static bool sh_master_key_file_path(
    const char *service_cstr,
    bool ephemeral,
    char *buf,
    size_t cap
) {
    if (!service_cstr || !buf || cap == 0 || ephemeral) {
        return false;
    }
    if (strcmp(service_cstr, "com.sayhand.master-key") != 0) {
        return false;
    }
    const char *override_path = getenv("SAYHAND_MASTER_KEY_FILE");
    if (override_path && override_path[0] != '\0') {
        int n = snprintf(buf, cap, "%s", override_path);
        return n > 0 && (size_t)n < cap;
    }
    const char *home = getenv("HOME");
    if (!home || home[0] == '\0') {
        return false;
    }
    int n = snprintf(buf, cap, "%s/.sayhand/.master-key", home);
    return n > 0 && (size_t)n < cap;
}

static bool sh_read_master_key_file(const char *path, uint8_t out_key[32]) {
    if (!path || !out_key) {
        return false;
    }
    int fd = open(path, O_RDONLY | O_NOFOLLOW);
    if (fd < 0) {
        return false;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_uid != getuid() || st.st_size != (off_t)SH_KEY_LEN) {
        close(fd);
        return false;
    }
    if ((st.st_mode & 0077) != 0) {
        (void)fchmod(fd, 0600);
    }
    size_t total = 0;
    while (total < SH_KEY_LEN) {
        ssize_t n = read(fd, out_key + total, SH_KEY_LEN - total);
        if (n < 0) {
            if (errno == EINTR) continue;
            sh_zero(out_key, SH_KEY_LEN);
            close(fd);
            return false;
        }
        if (n == 0) {
            sh_zero(out_key, SH_KEY_LEN);
            close(fd);
            return false;
        }
        total += (size_t)n;
    }
    close(fd);
    return true;
}

static bool sh_write_master_key_file(const char *path, const uint8_t key[32]) {
    if (!path || !key) {
        return false;
    }
    char parent[PATH_MAX];
    int pn = snprintf(parent, sizeof(parent), "%s", path);
    if (pn <= 0 || (size_t)pn >= sizeof(parent)) {
        return false;
    }
    char *slash = strrchr(parent, '/');
    if (slash && slash != parent) {
        *slash = '\0';
        if (mkdir(parent, 0700) != 0 && errno != EEXIST) {
            return false;
        }
    }
    char tmp[PATH_MAX];
    int tn = snprintf(tmp, sizeof(tmp), "%s.tmp.%d", path, (int)getpid());
    if (tn <= 0 || (size_t)tn >= sizeof(tmp)) {
        return false;
    }
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0600);
    if (fd < 0) {
        return false;
    }
    (void)fchmod(fd, 0600);
    size_t total = 0;
    while (total < SH_KEY_LEN) {
        ssize_t n = write(fd, key + total, SH_KEY_LEN - total);
        if (n < 0) {
            if (errno == EINTR) continue;
            close(fd);
            (void)unlink(tmp);
            return false;
        }
        total += (size_t)n;
    }
    if (fsync(fd) != 0) {
        close(fd);
        (void)unlink(tmp);
        return false;
    }
    if (close(fd) != 0) {
        (void)unlink(tmp);
        return false;
    }
    if (rename(tmp, path) != 0) {
        (void)unlink(tmp);
        return false;
    }
    return true;
}

static OSStatus sh_load_master_key(
    const char *service_cstr,
    bool ephemeral,
    bool bypass_cache,
    uint8_t out_key[32]
) {
    if (!service_cstr || service_cstr[0] == '\0' || !out_key) {
        return errSecParam;
    }
    NSString *service = [NSString stringWithUTF8String:service_cstr];
    NSString *account = [NSString stringWithUTF8String:SH_KEYCHAIN_ACCOUNT];
    if (!service) return errSecParam;

    char file_path[PATH_MAX];
    bool use_file = sh_master_key_file_path(service_cstr, ephemeral, file_path, sizeof(file_path));
    NSString *cacheKey = use_file ? [NSString stringWithFormat:@"%@::%s", service, file_path] : service;

    @synchronized(sh_cache_lock()) {
        if (!bypass_cache) {
            NSData *cached = g_key_cache[cacheKey];
            if (cached && cached.length == SH_KEY_LEN) {
                memcpy(out_key, cached.bytes, SH_KEY_LEN);
                return errSecSuccess;
            }
        }

        if (use_file && sh_read_master_key_file(file_path, out_key)) {
            g_key_cache[cacheKey] = [NSData dataWithBytes:out_key length:SH_KEY_LEN];
            return errSecSuccess;
        }

        NSDictionary *query = @{
            (__bridge NSString *)kSecClass: (__bridge NSString *)kSecClassGenericPassword,
            (__bridge NSString *)kSecAttrService: service,
            (__bridge NSString *)kSecAttrAccount: account,
            (__bridge NSString *)kSecReturnData: @YES,
            (__bridge NSString *)kSecMatchLimit: (__bridge NSString *)kSecMatchLimitOne,
        };
        CFTypeRef result = NULL;
        OSStatus st = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
        if (st == errSecSuccess && result && CFGetTypeID(result) == CFDataGetTypeID()) {
            NSData *data = (__bridge_transfer NSData *)result;
            if (data.length == SH_KEY_LEN) {
                memcpy(out_key, data.bytes, SH_KEY_LEN);
                g_key_cache[cacheKey] = data;
                if (ephemeral) [g_ephemeral_services addObject:service];
                if (use_file) {
                    (void)sh_write_master_key_file(file_path, out_key);
                }
                return errSecSuccess;
            }
            return errSecDecode;
        }
        if (result) CFRelease(result);
        if (st != errSecItemNotFound) {
            return st;
        }

        uint8_t generated[32];
        if (!sh_random_bytes(generated, sizeof(generated))) {
            return errSecInternalError;
        }
        bool file_saved = use_file && sh_write_master_key_file(file_path, generated);
        NSData *keyData = [NSData dataWithBytes:generated length:sizeof(generated)];
        NSDictionary *add = @{
            (__bridge NSString *)kSecClass: (__bridge NSString *)kSecClassGenericPassword,
            (__bridge NSString *)kSecAttrService: service,
            (__bridge NSString *)kSecAttrAccount: account,
            (__bridge NSString *)kSecAttrAccessible: (__bridge NSString *)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            (__bridge NSString *)kSecAttrLabel: @"SayHand Master Key",
            (__bridge NSString *)kSecValueData: keyData,
        };
        st = SecItemAdd((__bridge CFDictionaryRef)add, NULL);
        if (st == errSecSuccess || file_saved) {
            memcpy(out_key, generated, sizeof(generated));
            g_key_cache[cacheKey] = keyData;
            if (ephemeral) [g_ephemeral_services addObject:service];
            sh_zero(generated, sizeof(generated));
            return errSecSuccess;
        }
        sh_zero(generated, sizeof(generated));

        if (st == errSecDuplicateItem) {
            result = NULL;
            st = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
            if (st == errSecSuccess && result && CFGetTypeID(result) == CFDataGetTypeID()) {
                NSData *data = (__bridge_transfer NSData *)result;
                if (data.length == SH_KEY_LEN) {
                    memcpy(out_key, data.bytes, SH_KEY_LEN);
                    g_key_cache[cacheKey] = data;
                    if (ephemeral) [g_ephemeral_services addObject:service];
                    if (use_file) {
                        (void)sh_write_master_key_file(file_path, out_key);
                    }
                    return errSecSuccess;
                }
                return errSecDecode;
            }
            if (result) CFRelease(result);
        }
        return st;
    }
}

static void sh_derive_subkey(const char *label, const uint8_t mk[32], uint8_t out_key[32]) {
    size_t label_len = strlen(label) + 1; // include terminating NUL for domain separation
    CC_SHA256_CTX ctx;
    CC_SHA256_Init(&ctx);
    CC_SHA256_Update(&ctx, label, (CC_LONG)label_len);
    CC_SHA256_Update(&ctx, mk, (CC_LONG)SH_KEY_LEN);
    CC_SHA256_Final(out_key, &ctx);
}

int sh_keychain_seal(
    const char *service_cstr,
    bool ephemeral,
    const uint8_t *plain,
    size_t plain_len,
    uint8_t **out_buf,
    size_t *out_len
) {
    if (!out_buf || !out_len) {
        return errSecParam;
    }
    *out_buf = NULL;
    *out_len = 0;
    @autoreleasepool {
        uint8_t mk[32], enc_key[32], mac_key[32], iv[16];
        OSStatus st = sh_load_master_key(service_cstr, ephemeral, false, mk);
        if (st != errSecSuccess) {
            sh_zero(mk, sizeof(mk));
            return (int)st;
        }
        if (!sh_random_bytes(iv, sizeof(iv))) {
            sh_zero(mk, sizeof(mk));
            return (int)errSecInternalError;
        }
        sh_derive_subkey("sayhand-enc-v1", mk, enc_key);
        sh_derive_subkey("sayhand-mac-v1", mk, mac_key);
        sh_zero(mk, sizeof(mk));

        size_t ct_cap = plain_len + kCCBlockSizeAES128;
        size_t total_cap = sizeof(SH_SEAL_MAGIC) + SH_IV_LEN + ct_cap + SH_TAG_LEN;
        uint8_t *buf = (uint8_t *)malloc(total_cap);
        if (!buf) {
            sh_zero(enc_key, sizeof(enc_key));
            sh_zero(mac_key, sizeof(mac_key));
            sh_zero(iv, sizeof(iv));
            return (int)errSecAllocate;
        }

        memcpy(buf, SH_SEAL_MAGIC, sizeof(SH_SEAL_MAGIC));
        memcpy(buf + sizeof(SH_SEAL_MAGIC), iv, SH_IV_LEN);
        uint8_t *ct_ptr = buf + sizeof(SH_SEAL_MAGIC) + SH_IV_LEN;
        size_t ct_len = 0;
        static const uint8_t empty[1] = {0};
        CCCryptorStatus cst = CCCrypt(
            kCCEncrypt,
            kCCAlgorithmAES,
            kCCOptionPKCS7Padding,
            enc_key,
            SH_KEY_LEN,
            iv,
            plain_len > 0 && plain ? plain : empty,
            plain_len,
            ct_ptr,
            ct_cap,
            &ct_len
        );
        sh_zero(enc_key, sizeof(enc_key));
        sh_zero(iv, sizeof(iv));
        if (cst != kCCSuccess) {
            sh_zero(mac_key, sizeof(mac_key));
            sh_zero(buf, total_cap);
            free(buf);
            return (int)cst;
        }

        size_t body_len = sizeof(SH_SEAL_MAGIC) + SH_IV_LEN + ct_len;
        CCHmac(kCCHmacAlgSHA256, mac_key, SH_KEY_LEN, buf, body_len, buf + body_len);
        sh_zero(mac_key, sizeof(mac_key));

        *out_buf = buf;
        *out_len = body_len + SH_TAG_LEN;
        return 0;
    }
}

int sh_keychain_unseal(
    const char *service_cstr,
    bool ephemeral,
    const uint8_t *sealed,
    size_t sealed_len,
    uint8_t **out_buf,
    size_t *out_len
) {
    if (!out_buf || !out_len || !sealed) {
        return errSecParam;
    }
    *out_buf = NULL;
    *out_len = 0;
    const size_t min_len = sizeof(SH_SEAL_MAGIC) + SH_IV_LEN + kCCBlockSizeAES128 + SH_TAG_LEN;
    if (sealed_len < min_len || memcmp(sealed, SH_SEAL_MAGIC, sizeof(SH_SEAL_MAGIC)) != 0) {
        return (int)errSecDecode;
    }

    @autoreleasepool {
        uint8_t mk[32], enc_key[32], mac_key[32], expected[32];
        OSStatus st = sh_load_master_key(service_cstr, ephemeral, false, mk);
        if (st != errSecSuccess) {
            sh_zero(mk, sizeof(mk));
            return (int)st;
        }
        sh_derive_subkey("sayhand-enc-v1", mk, enc_key);
        sh_derive_subkey("sayhand-mac-v1", mk, mac_key);
        sh_zero(mk, sizeof(mk));

        size_t body_len = sealed_len - SH_TAG_LEN;
        CCHmac(kCCHmacAlgSHA256, mac_key, SH_KEY_LEN, sealed, body_len, expected);
        sh_zero(mac_key, sizeof(mac_key));

        const uint8_t *tag = sealed + body_len;
        uint8_t diff = 0;
        for (size_t i = 0; i < SH_TAG_LEN; i++) {
            diff |= (uint8_t)(expected[i] ^ tag[i]);
        }
        sh_zero(expected, sizeof(expected));
        if (diff != 0) {
            sh_zero(enc_key, sizeof(enc_key));
            return (int)errSecAuthFailed;
        }

        const uint8_t *iv = sealed + sizeof(SH_SEAL_MAGIC);
        const uint8_t *ct = iv + SH_IV_LEN;
        size_t ct_len = body_len - sizeof(SH_SEAL_MAGIC) - SH_IV_LEN;
        uint8_t *plain = (uint8_t *)malloc(ct_len > 0 ? ct_len : 1);
        if (!plain) {
            sh_zero(enc_key, sizeof(enc_key));
            return (int)errSecAllocate;
        }

        size_t plain_len = 0;
        CCCryptorStatus cst = CCCrypt(
            kCCDecrypt,
            kCCAlgorithmAES,
            kCCOptionPKCS7Padding,
            enc_key,
            SH_KEY_LEN,
            iv,
            ct,
            ct_len,
            plain,
            ct_len,
            &plain_len
        );
        sh_zero(enc_key, sizeof(enc_key));
        if (cst != kCCSuccess) {
            sh_zero(plain, ct_len > 0 ? ct_len : 1);
            free(plain);
            return (int)cst;
        }

        *out_buf = plain;
        *out_len = plain_len;
        return 0;
    }
}

void sh_crypto_free(uint8_t *buf, size_t len) {
    if (!buf) return;
    sh_zero(buf, len);
    free(buf);
}

int sh_keychain_roundtrip_probe(const char *service_cstr) {
    if (!service_cstr || service_cstr[0] == '\0') {
        return (int)errSecParam;
    }
    @autoreleasepool {
        (void)sh_keychain_delete(service_cstr);
        uint8_t mk1[32], mk2[32];
        OSStatus st = sh_load_master_key(service_cstr, true, true, mk1);
        if (st != errSecSuccess) {
            sh_zero(mk1, sizeof(mk1));
            return (int)st;
        }
        // Re-read directly from Keychain (bypassing in-process cache)
        st = sh_load_master_key(service_cstr, true, true, mk2);
        bool match = (st == errSecSuccess && memcmp(mk1, mk2, sizeof(mk1)) == 0);
        sh_zero(mk1, sizeof(mk1));
        sh_zero(mk2, sizeof(mk2));
        bool deleted = sh_keychain_delete(service_cstr);
        if (st != errSecSuccess) return (int)st;
        if (!match) return (int)errSecDecode;
        if (!deleted) return (int)errSecIO;
        return 0;
    }
}

// ---------------------------------------------------------------------------
// POSIX flock helper
// ---------------------------------------------------------------------------

int sh_flock_try(int fd, bool exclusive) {
    if (fd < 0) {
        return -1;
    }
    int op = (exclusive ? LOCK_EX : LOCK_SH) | LOCK_NB;
    if (flock(fd, op) == 0) {
        return 1;
    }
    if (errno == EWOULDBLOCK || errno == EAGAIN) {
        return 0;
    }
    return -1;
}

// ---------------------------------------------------------------------------
// macOS System Proxy (SystemConfiguration / SCDynamicStoreCopyProxies)
// ---------------------------------------------------------------------------

static bool sh_append_proxy_entry(
    NSDictionary *dict,
    CFStringRef enableKey,
    CFStringRef hostKey,
    CFStringRef portKey,
    NSString *scheme,
    NSMutableArray<NSString *> *parts
) {
    NSNumber *enabled = dict[(__bridge NSString *)enableKey];
    if (!enabled || ![enabled boolValue]) {
        return false;
    }
    NSString *host = dict[(__bridge NSString *)hostKey];
    NSNumber *port = dict[(__bridge NSString *)portKey];
    if (!host || ![host isKindOfClass:[NSString class]]) {
        return false;
    }
    host = [host stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
    if (host.length == 0 || !port || [port intValue] <= 0) {
        return false;
    }
    NSString *formatted = [host containsString:@":"]
        ? [NSString stringWithFormat:@"%@=[%@]:%d", scheme, host, [port intValue]]
        : [NSString stringWithFormat:@"%@=%@:%d", scheme, host, [port intValue]];
    [parts addObject:formatted];
    return true;
}

bool sh_system_proxy_copy(char *server_buf, size_t server_cap, char *bypass_buf, size_t bypass_cap) {
    if (!server_buf || server_cap == 0 || !bypass_buf || bypass_cap == 0) {
        return false;
    }
    server_buf[0] = '\0';
    bypass_buf[0] = '\0';

    @autoreleasepool {
        CFDictionaryRef cf = SCDynamicStoreCopyProxies(NULL);
        if (!cf) {
            return false;
        }
        NSDictionary *dict = (__bridge_transfer NSDictionary *)cf;
        NSMutableArray<NSString *> *parts = [[NSMutableArray alloc] init];
        bool ok_http = sh_append_proxy_entry(
            dict,
            kSCPropNetProxiesHTTPEnable,
            kSCPropNetProxiesHTTPProxy,
            kSCPropNetProxiesHTTPPort,
            @"http",
            parts
        );
        bool ok_https = sh_append_proxy_entry(
            dict,
            kSCPropNetProxiesHTTPSEnable,
            kSCPropNetProxiesHTTPSProxy,
            kSCPropNetProxiesHTTPSPort,
            @"https",
            parts
        );
        if (!ok_http && !ok_https) {
            return false;
        }
        NSString *server = [parts componentsJoinedByString:@";"];

        NSMutableArray<NSString *> *bypass = [[NSMutableArray alloc] init];
        NSArray *exceptions = dict[(__bridge NSString *)kSCPropNetProxiesExceptionsList];
        if ([exceptions isKindOfClass:[NSArray class]]) {
            for (id item in exceptions) {
                if ([item isKindOfClass:[NSString class]]) {
                    NSString *s = [(NSString *)item stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
                    if (s.length > 0) {
                        [bypass addObject:s];
                    }
                }
            }
        }
        NSNumber *exclSimple = dict[(__bridge NSString *)kSCPropNetProxiesExcludeSimpleHostnames];
        if (exclSimple && [exclSimple boolValue]) {
            [bypass addObject:@"<local>"];
        }
        NSString *bypassStr = [bypass componentsJoinedByString:@";"];
        sh_copy_cstr([server UTF8String], server_buf, server_cap);
        sh_copy_cstr([bypassStr UTF8String], bypass_buf, bypass_cap);
        return true;
    }
}

// ---------------------------------------------------------------------------
// Network reachability (NWPathMonitor) & System Locale (NSLocale)
// ---------------------------------------------------------------------------

static atomic_int g_net_online = 1;
static nw_path_monitor_t g_path_monitor = nil;
static dispatch_semaphore_t g_net_ready_sem = nil;
static atomic_bool g_net_signaled = false;

bool sh_network_online(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        g_net_ready_sem = dispatch_semaphore_create(0);
        dispatch_queue_t q = dispatch_queue_create("com.sayhand.net-monitor", DISPATCH_QUEUE_SERIAL);
        nw_path_monitor_t mon = nw_path_monitor_create();
        nw_path_monitor_set_update_handler(mon, ^(nw_path_t path) {
            int online = (nw_path_get_status(path) == nw_path_status_satisfied) ? 1 : 0;
            atomic_store(&g_net_online, online);
            if (!atomic_exchange(&g_net_signaled, true)) {
                dispatch_semaphore_signal(g_net_ready_sem);
            }
        });
        nw_path_monitor_set_queue(mon, q);
        nw_path_monitor_start(mon);
        g_path_monitor = mon;
    });
    if (!atomic_load(&g_net_signaled) && g_net_ready_sem) {
        dispatch_semaphore_wait(g_net_ready_sem, dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC));
    }
    return atomic_load(&g_net_online) != 0;
}

bool sh_locale_is_chinese(void) {
    @autoreleasepool {
        NSString *first = [NSLocale preferredLanguages].firstObject;
        if (first && first.length > 0) {
            return [[first lowercaseString] hasPrefix:@"zh"];
        }
        NSString *code = [[NSLocale currentLocale] languageCode];
        return code && [[code lowercaseString] isEqualToString:@"zh"];
    }
}
