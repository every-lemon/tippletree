use tipple_provider::{
    anthropic::build_request_body as anthropic_body, gemini::build_request_body as gemini_body,
    openai::build_request_body as openai_body, ChatRequest, Content, ImageContent, Message, Role,
};

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

fn request() -> ChatRequest {
    let image = ImageContent::from_bytes(&PNG, None, 1024).unwrap();
    ChatRequest {
        model: "model".to_string(),
        messages: vec![Message::new(
            Role::User,
            vec![Content::text("look"), Content::image(image)],
        )],
        system: None,
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        thinking_budget_tokens: None,
    }
}

#[test]
fn anthropic_encodes_base64_image_source() {
    let body = anthropic_body(&request());
    let content = body["messages"][0]["content"].as_array().unwrap();
    let image = content
        .iter()
        .find(|block| block["type"] == "image")
        .unwrap();
    assert_eq!(image["source"]["type"], "base64");
    assert_eq!(image["source"]["media_type"], "image/png");
    assert!(!image["source"]["data"].as_str().unwrap().is_empty());
}

#[test]
fn openai_encodes_image_data_url() {
    let body = openai_body(&request());
    let content = body["messages"][0]["content"].as_array().unwrap();
    let image = content
        .iter()
        .find(|block| block["type"] == "image_url")
        .unwrap();
    let url = image["image_url"]["url"].as_str().unwrap();
    assert!(url.starts_with("data:image/png;base64,"));
    assert!(url.len() > "data:image/png;base64,".len());
}

#[test]
fn gemini_encodes_inline_data() {
    let body = gemini_body(&request());
    let parts = body["contents"][0]["parts"].as_array().unwrap();
    let image = parts
        .iter()
        .find(|part| part.get("inlineData").is_some())
        .unwrap();
    assert_eq!(image["inlineData"]["mimeType"], "image/png");
    assert!(!image["inlineData"]["data"].as_str().unwrap().is_empty());
}
