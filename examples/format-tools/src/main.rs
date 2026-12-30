use serde_json::{Value, json};

fn convert(request: &Value) -> Result<String, &'static str> {
    if request["version"] != 1 || request["action"] != "normalize" {
        return Err("不支持的操作");
    }
    let text = request["input"].as_str().ok_or("需要文本输入")?;
    match request["options"]["letterCase"].as_str() {
        Some("upper") => Ok(text.to_uppercase()),
        Some("lower") => Ok(text.to_lowercase()),
        _ => Err("请选择 upper 或 lower"),
    }
}

fn main() {
    let request: Value = serde_json::from_reader(std::io::stdin().lock()).unwrap_or_default();
    let response = match convert(&request) {
        Ok(output) => json!({"version":1,"output":output}),
        Err(error) => json!({"version":1,"error":error}),
    };
    println!("{response}");
}

#[test]
fn unicode_case() {
    assert_eq!(convert(&json!({"version":1,"action":"normalize","input":"Aa 你好","options":{"letterCase":"lower"}})).unwrap(),"aa 你好");
}
