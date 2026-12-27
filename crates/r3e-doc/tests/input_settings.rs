//! FP5-B 场景级输入设置 `input.camera`（方案 §6.5）：
//! 反序列化只认 `engine` / `script`，且该字段不进 `state_hash`。

use r3e_core::CameraInputMode;
use r3e_doc::Document;

#[test]
fn unknown_camera_mode_is_rejected() {
    let err = Document::from_json_str(r#"{"input":{"camera":"auto"}}"#)
        .expect_err("未知 input.camera 取值必须拒绝，不得静默回退");
    let msg = format!("{err}");
    assert!(
        msg.contains("auto") || msg.contains("unknown variant"),
        "错误信息应指明非法取值：{msg}"
    );
    // 合法值与缺省均可解析。
    assert!(Document::from_json_str(r#"{"input":{"camera":"script"}}"#).is_ok());
    assert!(Document::from_json_str(r#"{"input":{}}"#).is_ok());
    assert!(Document::from_json_str("{}").is_ok());
}

#[test]
fn input_settings_do_not_change_state_hash() {
    let engine = Document::from_json_str(r#"{"name":"h"}"#).unwrap();
    let script = Document::from_json_str(r#"{"name":"h","input":{"camera":"script"}}"#).unwrap();
    assert_eq!(engine.input_settings.camera, CameraInputMode::Engine);
    assert_eq!(script.input_settings.camera, CameraInputMode::Script);
    assert_eq!(
        engine.state_hash(),
        script.state_hash(),
        "input.camera 只影响输入通道归属，不得进 state_hash"
    );

    // 该字段不参与哈希，运行期切换相机归属同样不影响 undo / 回放。
    let with_engine =
        Document::from_json_str(r#"{"name":"h","input":{"camera":"engine"}}"#).unwrap();
    assert_eq!(engine.state_hash(), with_engine.state_hash());
}
