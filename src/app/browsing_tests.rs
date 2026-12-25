use super::*;
#[test]
fn collapsed_formats_and_task_groups_remain_searchable() {
    assert!(tool_matches_search(
        Tool::ToVideo(VideoFormat::Swf),
        &["swf".into(), "video".into()]
    ));
    assert!(tool_matches_search(
        Tool::ToAudio(AudioFormat::Ape),
        &["ape".into(), "audio".into()]
    ));
    assert!(tool_matches_search(
        Tool::AudioDenoise,
        &["audio".into(), "clean".into()]
    ));
    assert!(!tool_matches_search(
        Tool::ToAudio(AudioFormat::Mp3),
        &["clean".into()]
    ));
    assert!(tool_matches_search(
        Tool::Trim,
        &["trim".into(), "audio".into()]
    ));
}
#[test]
fn back_navigation_restores_the_same_browsing_scroll_state() {
    assert_ne!(
        browse_scroll_id(Category::Video, false, false),
        browse_scroll_id(Category::Audio, false, false)
    );
    assert_eq!(
        browse_scroll_id(Category::Video, false, true),
        browse_scroll_id(Category::Audio, false, true)
    );
    assert_eq!(
        browse_scroll_id(Category::Video, true, false),
        browse_scroll_id(Category::Audio, true, false)
    );
    assert_ne!(
        browse_scroll_id(Category::Video, true, false),
        browse_scroll_id(Category::Video, false, true)
    );
}
