use super::*;
use crate::wire::tests::{Asked, Reply, service};
use std::sync::{Arc, Mutex};

fn hi() -> Sentence {
    Sentence { sound: crate::transcriber::tests::speech(1.0), text: "请帮我打开记事本" }
}

fn says(status: u16, v: Value) -> Reply {
    (status, "application/json", v.to_string())
}

fn nothing() -> Reply {
    (404, "text/plain", "404 page not found".into())
}

async fn went(end: &str, model: &str, reply: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> (Result<Heard, Refusal>, Vec<Asked>) {
    let (url, got) = service(reply).await;
    let auth = Auth::Key(crate::key::Key::fake("sk-test"));
    let r = tried(&crate::vision::client().unwrap(), &format!("{url}{end}"), model, Some(&auth), &hi()).await;
    let got = got.lock().unwrap().clone();
    (r, got)
}

#[test]
fn where_it_is_asked() {
    let of = |a: &str, m: &str| places(a, m).unwrap();
    let all = of("https://api.siliconflow.cn/v1", "FunAudioLLM/SenseVoiceSmall");
    assert_eq!(all[0], (Way::Form, "https://api.siliconflow.cn/v1/audio/transcriptions".into()));
    assert_eq!(all.last().unwrap(), &(Way::Line, "wss://api.siliconflow.cn/v1/realtime".into()));
    // the whole address was copied: then nothing else is tried
    assert_eq!(of("https://x.com/openai/v1/audio/transcriptions", "m"), [(Way::Form, "https://x.com/openai/v1/audio/transcriptions".into())]);
    assert_eq!(of("https://api.deepseek.com/v1/tools/asr", "asr"), [(Way::Form, "https://api.deepseek.com/v1/tools/asr".into())]);
    assert_eq!(of("wss://x.com/v1/realtime?model=m", "m"), [(Way::Line, "wss://x.com/v1/realtime".into())]);
    assert_eq!(of("https://x.com/v1/chat/completions", "m"), [(Way::Asked, "https://x.com/v1/chat/completions".into()), (Way::Message, "https://x.com/v1/chat/completions".into())]);
    // Alibaba has its line somewhere else, and the names tell which model belongs to it
    let ali = "https://w1.cn-beijing.maas.aliyuncs.com/compatible-mode/v1";
    assert_eq!(of(ali, "qwen3-asr-flash")[0], (Way::Message, format!("{ali}/chat/completions")));
    assert_eq!(of(ali, "qwen3-asr-flash-realtime")[0], (Way::AliLine, "wss://w1.cn-beijing.maas.aliyuncs.com/api-ws/v1/realtime".into()));
    assert_eq!(of("wss://w1.cn-beijing.maas.aliyuncs.com/api-ws/v1/realtime", "m"), [(Way::AliLine, "wss://w1.cn-beijing.maas.aliyuncs.com/api-ws/v1/realtime".into())]);
    // the version was forgotten; a program on this computer
    assert_eq!(of("http://127.0.0.1:8000", "whisper")[..2], [(Way::Form, "http://127.0.0.1:8000/v1/audio/transcriptions".into()), (Way::Form, "http://127.0.0.1:8000/audio/transcriptions".into())]);
    // the same rules as for the other model
    assert_eq!(places("http://x.com/v1", "m"), Err(BadAddress::Open));
    assert_eq!(places("ws://x.com/v1/realtime", "m"), Err(BadAddress::Open));
    assert_eq!(places("https://x.com/v1?api_key=1", "m"), Err(BadAddress::Secret));
}

#[tokio::test]
async fn a_form_a_message_or_a_request() {
    let text = json!({"text": " 请帮我打开记事本。 "});
    let t = text.clone();
    let (r, got) = went("/v1", "whisper", move |a| if a.path == "/v1/audio/transcriptions" { says(200, t.clone()) } else { nothing() }).await;
    let r = r.unwrap();
    assert_eq!((r.way, got.len()), (Way::Form, 1));
    let form = got[0].body.as_str().unwrap();
    assert!(form.contains("name=\"model\"\r\n\r\nwhisper\r\n") && form.contains("filename=\"speech.wav\"") && got[0].head.contains("authorization: bearer sk-test"));
    // only a model that has to be asked to
    let chat = |text: Value| json!({"choices": [{"message": {"role": "assistant", "content": text}}]});
    let answer = chat(json!("<think>嗯</think>请帮我打开记事本"));
    let (r, got) = went("/v1", "omni", move |a| if a.path == "/v1/chat/completions" { says(200, answer.clone()) } else { nothing() }).await;
    assert_eq!(r.unwrap().way, Way::Asked);
    let parts = &got.last().unwrap().body["messages"][0]["content"];
    assert_eq!((parts[0]["type"].as_str(), parts[1]["input_audio"]["format"].as_str()), (Some("text"), Some("wav")));
    // only one that wants nothing but the recording, and says it in parts
    let answer = chat(json!([{"type": "text", "text": "請幫我打開記事本"}]));
    let (r, _) = went("/v1/chat/completions", "asr", move |a| if a.body["messages"][0]["content"][0]["type"] == "text" { says(400, json!({"error": {"message": "text is not supported"}})) } else { says(200, answer.clone()) }).await;
    assert_eq!(r.unwrap().way, Way::Message);
    // the recording has as many samples a second as every model takes
    let wav = BASE64.decode(parts[1]["input_audio"]["data"].as_str().unwrap()).unwrap();
    assert_eq!((u32::from_le_bytes(wav[24..28].try_into().unwrap()), (wav.len() - 44) / 2 / 160), (PLAIN_RATE, 100));
}

#[tokio::test]
async fn why_it_cannot_hear() {
    let why = async |reply: Box<dyn Fn(&Asked) -> Reply + Send + Sync>| went("/v1", "some-asr", reply).await.0.unwrap_err();
    assert_eq!(why(Box::new(|_| says(401, json!({"error": "bad key: sk-test"})))).await, Refusal::Key("bad key: [key]".into()));
    assert_eq!(why(Box::new(|_| says(402, json!({})))).await, Refusal::Money);
    assert_eq!(why(Box::new(|_| nothing())).await, Refusal::NotAnApi);
    assert_eq!(why(Box::new(|_| (200, "text/html", "<html></html>".into()))).await, Refusal::NotAnApi);
    assert_eq!(why(Box::new(|_| says(200, json!({"text": "谢谢观看"})))).await, Refusal::Deaf);
    assert_eq!(why(Box::new(|_| says(200, json!({"text": ""})))).await, Refusal::Deaf);
    let names = why(Box::new(|a| match a.path.as_str() {
        "/v1/models" => says(200, json!({"data": [{"id": "x/some-asr-2"}, {"id": "other"}]})),
        "/v1/audio/transcriptions" => says(404, json!({"error": {"message": "model some-asr does not exist"}})),
        _ => nothing(),
    }))
    .await;
    assert_eq!(names, Refusal::NoModel(vec!["x/some-asr-2".into()]));
    // the key is in none of the reasons
    let told = why(Box::new(|_| says(400, json!({"error": {"message": "what is sk-test"}})))).await;
    assert!(matches!(&told, Refusal::Other(e) if !e.contains("sk-test")), "{told:?}");
}

/// Stands in for a service with a line. What was sent, without the sound, and how many samples there were.
async fn line(answers: fn(usize) -> Vec<Value>) -> (String, Arc<Mutex<(String, Vec<Value>, usize)>>) {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (url, got) = (format!("ws://{}/v1/realtime", server.local_addr().unwrap()), Arc::new(Mutex::new((String::new(), vec![], 0))));
    let all = got.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = server.accept().await {
            let path = all.clone();
            #[allow(clippy::result_large_err)]
            let look = move |r: &Request, back: tungstenite::handshake::server::Response| {
                path.lock().unwrap().0 = r.uri().to_string();
                Ok(back)
            };
            let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(s, look).await else { continue };
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "input_audio_buffer.append" {
                    all.lock().unwrap().2 += BASE64.decode(v["audio"].as_str().unwrap()).unwrap().len() / 2;
                    continue;
                }
                let commit = v["type"] == "input_audio_buffer.commit";
                all.lock().unwrap().1.push(v);
                if commit {
                    let n = all.lock().unwrap().2;
                    for a in answers(n) {
                        let _ = ws.send(Message::text(a.to_string())).await;
                    }
                }
            }
        }
    });
    (url, got)
}

const DONE: &str = "conversation.item.input_audio_transcription.completed";

#[tokio::test]
async fn over_an_open_line() {
    let good = |_| vec![json!({"type": "input_audio_buffer.committed", "item_id": "a"}), json!({"type": DONE, "item_id": "a", "transcript": "请帮我打开记事本。"})];
    let (url, got) = line(good).await;
    let http = crate::vision::client().unwrap();
    let r = tried(&http, &url, "live-model", None, &hi()).await.unwrap();
    assert_eq!((r.way, r.address), (Way::Line, url));
    let (path, said, samples) = got.lock().unwrap().clone();
    assert_eq!((path.as_str(), samples % 24000), ("/v1/realtime?intent=transcription", 0));
    assert_eq!((said[0]["session"]["type"].as_str(), said[0]["session"]["audio"]["input"]["transcription"]["model"].as_str()), (Some("transcription"), Some("live-model")));
    // as Alibaba has it
    let (url, got) = line(good).await;
    let open = Open { way: Way::AliLine, address: url, model: "asr-rt".into() };
    assert_eq!(open.say(None, &hi().sound).await.unwrap().0, "请帮我打开记事本。");
    let (path, said, samples) = got.lock().unwrap().clone();
    assert_eq!((path.as_str(), samples / 160), ("/v1/realtime?model=asr-rt", 100));
    assert_eq!((said[0]["session"]["sample_rate"].as_u64(), said[0]["session"]["turn_detection"].is_null()), (Some(16000), true));
    let (url, _) = line(|_| vec![json!({"type": "error", "error": {"message": "Model not found: x"}})]).await;
    assert_eq!(tried(&http, &url, "x", None, &hi()).await.unwrap_err(), Refusal::NoModel(vec![]));
}

#[test]
fn the_words_so_far() {
    let mut w = String::new();
    let o = |way| Open { way, address: String::new(), model: String::new() };
    let partial = |a: &str, b: &str| json!({"type": "conversation.item.input_audio_transcription.text", "text": a, "stash": b});
    let ali = o(Way::AliLine);
    assert_eq!(ali.told(&partial("", "今天"), &mut w), Told::SoFar("今天".into()));
    assert_eq!(ali.told(&partial("今天天气", "不错"), &mut w), Told::SoFar("今天天气不错".into()));
    let mut w = String::new();
    let delta = |s: &str| json!({"type": "conversation.item.input_audio_transcription.delta", "delta": s});
    assert_eq!(o(Way::Line).told(&delta(" 打开"), &mut w), Told::SoFar("打开".into()));
    assert_eq!(o(Way::Line).told(&delta("记事本"), &mut w), Told::SoFar("打开记事本".into()));
    assert_eq!(ali.told(&json!({"type": "session.created"}), &mut w), Told::Nothing);
}

#[test]
fn whether_it_is_the_same() {
    let said = "请帮我打开记事本";
    assert!(same(said, "请帮我打开记事本。") && same(said, "請幫我打開記事本") && same(said, "帮我打开，记事本") && same("Please open the notepad", "please open the Note Pad."));
    assert!(!same(said, "谢谢观看") && !same(said, "") && !same("Please open the notepad", "Thank you."));
}

#[test]
fn windows_reads_the_sentence() {
    // whatever voices there are: there is something to hear, and it is short
    for lang in [Lang::Zh, Lang::En] {
        let s = sentence(lang);
        assert!(crate::transcriber::speaks(&s.sound) && s.sound.len() < 8 * RATE as usize, "{}", s.sound.len());
        println!("{lang:?}: {} {} ms", s.text, s.sound.len() * 1000 / RATE as usize);
    }
}

#[test]
fn the_token_plan_has_a_place_of_its_own() {
    let of = |a: &str, m: &str| places(a, m).unwrap();
    let native = "https://token-plan.maas.qianwenaiapi.com/api/v1/services/aigc/multimodal-generation/generation";
    let base = "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1";
    let upper = "HTTPS://TOKEN-PLAN.MAAS.QIANWENAIAPI.COM/compatible-mode/v1/";
    for written in [base.into(), upper.into(), native.into(), format!("{native}/"), format!("{base}/"), format!("{base}?x=1")] {
        assert_eq!(of(&written, "qwen-audio-3.0-asr-flash"), [(Way::QwenNative, native.into())], "{written}");
    }
    assert_eq!(of(base, " Qwen-Audio-3.0-ASR-Flash ")[0], (Way::QwenNative, native.into()));
    // another model there, or the same model elsewhere: nothing changes for them
    assert!(of(base, "other-asr").iter().all(|(w, _)| *w != Way::QwenNative));
    assert!(of("https://api.siliconflow.cn/v1", "qwen-audio-3.0-asr-flash").iter().all(|(w, _)| *w != Way::QwenNative));
}

#[tokio::test]
async fn the_token_plan_is_asked_with_the_recording_in_json() {
    let answer = json!({"output": {"text": " 请帮我打开记事本。 "}, "text": "请帮我打开记事本。", "usage": {"duration": 2}});
    let (url, got) = service(move |_| says(200, answer.clone())).await;
    let address = format!("{url}/api/v1/services/aigc/multimodal-generation/generation");
    let auth = HeaderValue::from_static("Bearer sk-test");
    let http = crate::vision::client().unwrap();
    let (text, _) = one(&http, Way::QwenNative, &address, "qwen-audio-3.0-asr-flash", Some(&auth), &[], &hi().sound).await.unwrap();
    assert_eq!(text, "请帮我打开记事本。");
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 1, "only its own place is asked");
    let a = &got[0];
    assert_eq!(a.path, "/api/v1/services/aigc/multimodal-generation/generation");
    assert!(a.head.contains("authorization: bearer sk-test") && a.head.contains("content-type: application/json"), "{}", a.head);
    assert_eq!(a.body["model"], "qwen-audio-3.0-asr-flash");
    assert!(a.body["messages"].is_null() && a.body["stream"].is_null(), "not the OpenAI question");
    let part = &a.body["input"]["messages"][0]["content"][0];
    assert_eq!(part["type"], "input_audio");
    let data = part["input_audio"]["data"].as_str().unwrap();
    let wav = BASE64.decode(data.strip_prefix("data:audio/wav;base64,").expect("a data URL")).unwrap();
    assert_eq!((u32::from_le_bytes(wav[24..28].try_into().unwrap()), (wav.len() - 44) / 2 / 160), (PLAIN_RATE, 100));
    assert_eq!(a.body["parameters"]["format"], "wav");
    assert_eq!(a.body["parameters"]["sample_rate"], 16000);
    assert_eq!(a.body["parameters"]["language_hints"], json!(["zh", "en"]));
    // what the user has set as likely spoken goes along instead
    let (url, got) = service(|_| says(200, json!({"output": {"text": "请帮我打开记事本。"}}))).await;
    let address = format!("{url}/api/v1/services/aigc/multimodal-generation/generation");
    one(&http, Way::QwenNative, &address, "qwen-audio-3.0-asr-flash", Some(&auth), &["zh".to_string()], &hi().sound).await.unwrap();
    assert_eq!(got.lock().unwrap()[0].body["parameters"]["language_hints"], json!(["zh"]));
}

#[test]
fn the_words_of_the_token_plan() {
    assert_eq!(words(&json!({"output": {"text": " 请帮我打开记事本。 "}, "text": "别的", "usage": {"duration": 2}})).unwrap(), "请帮我打开记事本。");
    assert_eq!(words(&json!({"text": " 请帮我打开记事本。 ", "usage": {"duration": 2}})).unwrap(), "请帮我打开记事本。");
    assert_eq!(words(&json!({"output": {"text": "   "}, "text": "请帮我打开记事本。"})).unwrap(), "请帮我打开记事本。");
    assert_eq!(words(&json!({"output": {}, "usage": {"duration": 1}})), None);
}

#[test]
fn a_native_heard_is_kept_and_the_old_ones_still_read() {
    let h = Heard { address: "https://token-plan.maas.qianwenaiapi.com/api/v1/services/aigc/multimodal-generation/generation".into(), way: Way::QwenNative, ms: 300 };
    let v = serde_json::to_value(&h).unwrap();
    assert_eq!(v["way"], "qwen_native");
    assert_eq!(serde_json::from_value::<Heard>(v).unwrap(), h);
    assert!(h.open("qwen-audio-3.0-asr-flash").is_none(), "no line there");
    let old: Heard = serde_json::from_str(r#"{"address":"https://x.com/v1/audio/transcriptions","way":"form","ms":120}"#).unwrap();
    assert_eq!(old.way, Way::Form);
}
