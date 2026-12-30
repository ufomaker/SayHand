use super::*;
use crate::key::Key;
use crate::wire::tests::{Asked, Reply, service};
use serde_json::json;

fn ok(v: Value) -> Reply {
    (200, "application/json", v.to_string())
}

fn no() -> Reply {
    (404, "text/plain", "404 page not found".into())
}

fn key() -> Auth {
    Auth::Key(Key::fake("sk-test"))
}

/// What is offered for the work and for speech by a service with this list.
async fn offered(list: Value) -> (Vec<String>, Vec<String>) {
    let (url, _) = service(move |_| ok(list.clone())).await;
    let http = crate::vision::client().unwrap();
    (ids(for_work(&http, &url, Some(&key())).await), ids(for_speech(&http, &url, Some(&key())).await))
}

fn ids(all: Vec<Offer>) -> Vec<String> {
    all.into_iter().map(|o| o.id).collect()
}

#[tokio::test]
async fn where_only_names_are_told_all_are_offered() {
    let names = ["gpt-image-2.6", "gpt-6-luna", "gpt-5.10", "gpt-5.9", "gpt-6.3-astra", "gpt-transcribe", "text-embedding-3-large", "gpt-6.1-terra-healthcare", "gpt-6.1-terra", "gpt-live-1.2", "GPT-6.2-sol", "whisper-1", "gpt-live-transcribe"];
    let list = json!({"object": "list", "data": names.map(|n| json!({"id": n, "object": "model", "created": 1, "owned_by": "x"}))});
    let (work, speech) = offered(list).await;
    assert_eq!(work, ["gpt-6.3-astra", "GPT-6.2-sol", "gpt-6.1-terra", "gpt-6.1-terra-healthcare", "gpt-6-luna", "gpt-5.10", "gpt-5.9", "gpt-image-2.6", "gpt-live-1.2", "gpt-live-transcribe", "gpt-transcribe", "text-embedding-3-large", "whisper-1"]);
    assert_eq!(speech[..5], ["gpt-live-transcribe", "gpt-transcribe", "whisper-1", "gpt-live-1.2", "gpt-6.3-astra"]);
    assert_eq!(speech[11..], ["gpt-image-2.6", "text-embedding-3-large"]);
}

#[tokio::test]
async fn what_says_that_it_is_for_something_else_is_left_out() {
    // OpenRouter
    let of = |id: &str, goes_in: &[&str], comes_out: &[&str], more: &[&str]| json!({"id": id, "name": "A name", "architecture": {"input_modalities": goes_in, "output_modalities": comes_out}, "supported_parameters": more});
    let list = json!({"data": [of("a/works", &["text", "image"], &["text"], &["tools", "top_p"]), of("a/blind", &["text"], &["text"], &["tools"]), of("a/no-hands", &["text", "image"], &["text"], &["top_p"]),
        of("a/painter", &["text", "image"], &["image"], &["tools"]), of("a/listens", &["text", "audio"], &["text"], &["top_p"]), of("a/works", &["text", "image"], &["text"], &["tools"])]});
    assert_eq!(offered(list).await, (vec!["a/works".into()], vec!["a/listens".into()]));
    // DeepSeek says it in another place
    let list = json!({"data": [{"id": "deepseek-flash", "input_modalities": ["text", "image"], "output_modalities": ["text"]}, {"id": "deepseek-pro", "input_modalities": ["text"], "output_modalities": ["text"]}]});
    assert_eq!(offered(list).await, (vec!["deepseek-flash".into()], vec![]));
    // Kimi, Mistral, Together
    let list = json!({"data": [{"id": "kimi-k3", "supports_image_in": true}, {"id": "moonshot-v1", "supports_image_in": false}, {"id": "small", "capabilities": {"completion_chat": true, "vision": true, "function_calling": true}},
        {"id": "ocr", "capabilities": {"completion_chat": false, "vision": true}}, {"id": "hears", "type": "transcribe"}, {"id": "paints", "type": "image"}, {"id": "talks", "type": "chat"}]});
    let (work, speech) = offered(list).await;
    assert_eq!(work, ["kimi-k3", "small", "talks"]);
    assert_eq!(speech, ["hears", "kimi-k3", "moonshot-v1", "small", "talks"]);
}

#[tokio::test]
async fn the_version_is_shown_where_the_id_leaves_it_out() {
    // as DeepSeek answered on 2026-12-29
    let list = json!({"object": "list", "data": [{"id": "deepseek-flash", "object": "model", "owned_by": "deepseek", "name": "DeepSeek-V4.1-Flash", "input_modalities": ["text", "image"], "output_modalities": ["text"]},
        {"id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek", "name": "DeepSeek-V4-Pro", "input_modalities": ["text", "image"], "output_modalities": ["text"]}]});
    let (url, _) = service(move |_| ok(list.clone())).await;
    let offer = |id: &str, full: &str| Offer { id: id.into(), full: full.into() };
    assert_eq!(for_work(&crate::vision::client().unwrap(), &url, Some(&key())).await, [offer("deepseek-flash", "DeepSeek-V4.1-Flash"), offer("deepseek-v4-pro", "")]);
    for (id, name, full) in [
        ("openai/gpt-5.10", "OpenAI: GPT-5.10", ""),
        ("claude-opus-5-6", "Claude Opus 5.6", ""),
        ("mistral-large-latest", " mistral-large-2612\n", "mistral-large-2612"),
        ("qwen-max", "千问 Max", ""),
        ("deepseek-flash", "", ""),
    ] {
        assert_eq!(read(&json!({"id": id, "name": name})).unwrap().full, full);
    }
    assert_eq!(read(&json!({"id": "opus", "display_name": "Claude Opus 5.6", "name": "x"})).unwrap().full, "Claude Opus 5.6");
    assert_eq!(read(&json!({"name": "v3"})).unwrap(), Told { id: "v3".into(), ..Told::default() }, "the name is all there is");
}

#[test]
fn what_a_model_is_called_is_remembered() {
    let (url, id) = ("https://api.deepseek.com/of-this-test", "deepseek-flash");
    assert_eq!(kept(url, id), None);
    for full in ["DeepSeek-V4.1-Flash", ""] {
        keep(url, id, full).unwrap();
        assert_eq!(kept(&format!("{url}/"), id).as_deref(), Some(full));
    }
}

#[tokio::test]
async fn a_list_that_comes_page_by_page() {
    let http = crate::vision::client().unwrap();
    // as Anthropic has it, at an address of its own
    let (url, got) = service(|a: &Asked| match a.path.as_str() {
        "/anthropic/v1/models?limit=1000" => ok(json!({"data": [{"id": "c-2", "type": "model", "capabilities": {"image_input": {"supported": true}}}], "has_more": true, "last_id": "c-2"})),
        "/anthropic/v1/models?limit=1000&after_id=c-2" => ok(json!({"data": [{"id": "c-1", "capabilities": {"image_input": {"supported": false}}}, {"id": "c-0"}], "has_more": true, "last_id": "c-0"})),
        _ => no(),
    })
    .await;
    assert_eq!(ids(for_work(&http, &format!("{url}/anthropic/v1/messages"), Some(&key())).await), ["c-2", "c-0"], "what came before it broke off counts");
    assert!(got.lock().unwrap().iter().take(3).all(|a| a.head.contains("x-api-key: sk-test") && a.head.contains("anthropic-version")));
    // the list of the whole service, if there is none of its own
    let (url, got) = service(|a: &Asked| if a.path == "/v1/models" { ok(json!({"data": [{"id": "d"}]})) } else { no() }).await;
    assert_eq!(ids(for_work(&http, &format!("{url}/anthropic"), Some(&key())).await), ["d"]);
    assert!(got.lock().unwrap().last().unwrap().head.contains("authorization: bearer sk-test"));
    // as 阿里云百炼 has it
    let (url, got) = service(|a: &Asked| {
        let n = if a.path.contains("page_no=1") { 0..2 } else { 2..3 };
        let models: Vec<Value> = n.map(|i| json!({"model": format!("qwen-{i}"), "name": "千问", "features": ["function-calling"], "inference_metadata": {"request_modality": ["Text", "Image"], "response_modality": ["Text"]}})).collect();
        ok(json!({"success": true, "output": {"total": 3, "page_size": 2, "models": models}}))
    })
    .await;
    let mut all = vec![];
    fill(&mut all, &http, Pages::Numbers, Url::parse(&format!("{url}/api/v1/models")).unwrap(), None).await;
    let all: Vec<Told> = all.iter().filter_map(read).collect();
    assert_eq!((all.len(), got.lock().unwrap().len()), (3, 2));
    assert_eq!(all[0], Told { id: "qwen-0".into(), sees: Some(true), hears: Some(false), writes: Some(true), calls: Some(true), ..Told::default() });
}

#[tokio::test]
async fn where_there_is_none() {
    let http = crate::vision::client().unwrap();
    for reply in [no(), ok(json!({"data": []})), (200, "text/html", "<html></html>".into()), (401, "application/json", "{}".into()), ok(json!({"data": [1, {}, {"id": " "}]}))] {
        let (url, _) = service(move |_| reply.clone()).await;
        assert!(for_work(&http, &url, Some(&key())).await.is_empty());
    }
    // the key is not sent where others could read it
    assert!(for_work(&http, "http://example.com/v1", Some(&key())).await.is_empty());
    assert!(for_work(&http, "", None).await.is_empty());
}

#[test]
fn where_the_list_is() {
    let of = |written: &str| places(written).into_iter().map(|(p, u)| format!("{}{u}", if p == Pages::Numbers { "# " } else { "" })).collect::<Vec<_>>();
    assert_eq!(of("https://x.com/v1/chat/completions"), ["https://x.com/v1/models"]);
    assert_eq!(of(" https://x.com "), ["https://x.com/v1/models", "https://x.com/models"]);
    assert_eq!(of("https://x.com/v1/audio/transcriptions"), ["https://x.com/v1/models"]);
    assert_eq!(of("https://api.deepseek.com/v1/tools/asr"), ["https://api.deepseek.com/v1/models"]);
    assert_eq!(of("wss://api.openai.com/v1/realtime?intent=transcription"), ["https://api.openai.com/v1/models"]);
    assert_eq!(of("wss://dashscope.aliyuncs.com/api-ws/v1/realtime"), ["# https://dashscope.aliyuncs.com/api/v1/models", "https://dashscope.aliyuncs.com/compatible-mode/v1/models"]);
    assert_eq!(of("https://dashscope.aliyuncs.com/compatible-mode/v1"), ["# https://dashscope.aliyuncs.com/api/v1/models", "https://dashscope.aliyuncs.com/compatible-mode/v1/models"]);
    assert_eq!(of("https://api.deepseek.com/anthropic"), ["https://api.deepseek.com/anthropic/v1/models", "https://api.deepseek.com/anthropic/models", "https://api.deepseek.com/v1/models", "https://api.deepseek.com/models"]);
    assert_eq!(of("https://generativelanguage.googleapis.com/v1beta/openai/"), ["https://generativelanguage.googleapis.com/v1beta/openai/models"]);
    assert_eq!(of("not an address at all"), Vec::<String>::new());
}
