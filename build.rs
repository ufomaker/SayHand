//! Puts the icons, the name and the look of the present controls of Windows into the program file.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets");
    #[cfg(target_os = "macos")]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
            println!("cargo:rerun-if-changed=src/macos/bridge.m");
            println!("cargo:rerun-if-changed=src/macos/ui_bridge.m");
            println!("cargo:rerun-if-changed=src/macos/crypto_bridge.m");
            cc::Build::new()
                .file("src/macos/bridge.m")
                .file("src/macos/ui_bridge.m")
                .file("src/macos/crypto_bridge.m")
                .flag("-fobjc-arc")
                .flag("-Wno-deprecated-declarations")
                .compile("sayhand_macos_bridge");
            // When the package also defines `[lib]` (used for Android cdylib), Cargo attaches
            // `rustc-link-lib` from build.rs to the library target rather than standalone bins/tests.
            let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
            let archive = format!("{out_dir}/libsayhand_macos_bridge.a");
            println!("cargo:rustc-link-arg={archive}");
            for fw in [
                "AVFoundation",
                "ScreenCaptureKit",
                "CoreMedia",
                "CoreVideo",
                "CoreGraphics",
                "CoreFoundation",
                "CoreText",
                "ApplicationServices",
                "Foundation",
                "AppKit",
                "WebKit",
                "QuartzCore",
                "Security",
                "SystemConfiguration",
                "Network",
            ] {
                println!("cargo:rustc-link-lib=framework={fw}");
                println!("cargo:rustc-link-arg=-framework");
                println!("cargo:rustc-link-arg={fw}");
            }
        }
    }
    #[cfg(windows)]
    {
        if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
            return;
        }
        winresource::WindowsResource::new()
            .set("ProductName", "SayHand")
            .set("FileDescription", "SayHand")
            // the numbers are in src/tray.rs
            .set_icon_with_id("assets/icon.ico", "1")
            .set_icon_with_id("assets/icon-off.ico", "2")
            .set_manifest(
                r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
</assembly>"#,
            )
            .compile()
            .expect("the resources of the program");
    }
}
