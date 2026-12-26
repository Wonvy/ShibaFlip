//! 会改动剪贴板，所以平时不运行，只在 GitHub 上运行。
use egui_winit::clipboard::Clipboard;

#[test]
#[ignore]
fn copy_and_paste() {
    // None 表示不用 Wayland，没有别的要求
    unsafe { Clipboard::new(None) }.set_text("ABCD-配对码".into());
    // 换一个新的来读，才能确定真的到了系统的剪贴板里
    assert_eq!(unsafe { Clipboard::new(None) }.get().as_deref(), Some("ABCD-配对码"));
}
