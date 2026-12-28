//! The language of the core messages before any host picks one. It lives in its own test
//! binary because the library is built here as a host sees it, not as in its unit tests.

use orbit_core::git::BranchInfo;
use orbit_core::i18n;
use orbit_core::remote::RemoteMessage;
use orbit_core::remote_library::no_home;
use orbit_core::ui_language::Language;

#[test]
fn core_messages_are_english_until_a_language_is_set() {
    assert_eq!(i18n::language(), Language::English);
    assert_eq!(
        i18n::tr("Esta pasta não está em um repositório git"),
        "This folder is not in a git repository"
    );
}

#[test]
fn replies_sent_to_devices_are_english_by_default() {
    let RemoteMessage::Error { message, .. } = no_home() else {
        panic!("expected an error");
    };
    assert_eq!(message, "Could not find the user's home folder.");

    let detached = BranchInfo {
        oid: Some("abcdef0123456789".into()),
        ..BranchInfo::default()
    };
    assert_eq!(detached.display_name(), "Detached HEAD at abcdef0");
    assert_eq!(BranchInfo::default().display_name(), "Detached HEAD");
}
