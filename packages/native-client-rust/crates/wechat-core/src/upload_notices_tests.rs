use super::*;

// Synthetic bodies shaped like the notice and file the official Linux client
// 4.1.13.26 sent in a lab capture (indented notice with a CDATA title and no
// CDN fields; a file whose `overwrite_newmsgid` holds the notice's server ID).
// The values are made up; our own encoder writes neither form.
const NOTICE: &str = "<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n\t\t<title><![CDATA[lab-report.bin]]></title>\n\t\t\n\t\t    <type>74</type>\n\t\t\n\t\t<showtype>0</showtype>\n\t\t<appattach>\n\t\t\t<totallen>31457280</totallen>\n\t\t\t<fileext><![CDATA[bin]]></fileext>\n\t\t\t<fileuploadtoken>v1_synthetic</fileuploadtoken>\n\t\t\t<status>0</status>\n\t\t\t<cdnthumblength>0</cdnthumblength>\n\t\t</appattach>\n\t\t<md5><![CDATA[00000000000000000000000000000000]]></md5>\n\t</appmsg>\n\t<fromusername>wxid_sender</fromusername>\n</msg>";
const FILE: &str = "<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"wx0000000000000000\" sdkver=\"0\">\n\t\t<title>lab-report.bin</title>\n\t\t<des />\n\t\t<type>6</type>\n\t\t<appattach>\n\t\t\t<totallen>31457280</totallen>\n\t\t\t<attachid>@cdn_synthetic_1</attachid>\n\t\t\t<fileext>bin</fileext>\n\t\t\t<cdnattachurl>synthetic</cdnattachurl>\n\t\t\t<aeskey>00000000000000000000000000000000</aeskey>\n\t\t\t<encryver>0</encryver>\n\t\t\t<overwrite_newmsgid>262218226800000001</overwrite_newmsgid>\n\t\t\t<fileuploadtoken>v1_synthetic</fileuploadtoken>\n\t\t</appattach>\n\t</appmsg>\n\t<fromusername>wxid_sender</fromusername>\n</msg>\n";

#[test]
fn notices_and_files_that_name_them_are_recognized() {
    assert_eq!(upload_role(NOTICE.as_bytes()), Some(UploadRole::Notice));
    let file = Some(UploadRole::File {
        subtype: 6,
        notice: 262_218_226_800_000_001,
    });
    assert_eq!(upload_role(FILE.as_bytes()), file);
    assert_eq!(named_notice(FILE.as_bytes()), Some(262_218_226_800_000_001));
    assert_eq!(named_notice(NOTICE.as_bytes()), None);
    // A group body keeps its sender prefix.
    let group = format!("wxid_sender:\n{FILE}");
    assert_eq!(upload_role(group.as_bytes()), file);
    // The other notice and file forms.
    assert_eq!(
        upload_role(NOTICE.replace("<type>74<", "<type>131<").as_bytes()),
        Some(UploadRole::Notice)
    );
    assert_eq!(
        upload_role(FILE.replace("<type>6<", "<type>130<").as_bytes()),
        Some(UploadRole::File {
            subtype: 130,
            notice: 262_218_226_800_000_001
        })
    );
}

#[test]
fn files_without_a_usable_notice_id_and_other_subtypes_are_left_alone() {
    let without = FILE.replace(
        "\t\t\t<overwrite_newmsgid>262218226800000001</overwrite_newmsgid>\n",
        "",
    );
    assert_eq!(upload_role(without.as_bytes()), None);
    for value in ["0", "", "not-a-number", "-5"] {
        let body = FILE.replace("262218226800000001", value);
        assert_eq!(upload_role(body.as_bytes()), None, "{value:?}");
    }
    // A third-party attachment (no attachid, a tpurl) is not read, as officially.
    let third_party = FILE.replace("@cdn_synthetic_1", "").replace(
        "<fileext>bin</fileext>",
        "<tpurl>https://example.invalid/f</tpurl>",
    );
    assert_eq!(upload_role(third_party.as_bytes()), None);
    for other in ["<type>5<", "<type>57<", "<type>2000<"] {
        assert_eq!(
            upload_role(FILE.replace("<type>6<", other).as_bytes()),
            None
        );
    }
    assert_eq!(upload_role(b"plain text"), None);
    assert_eq!(upload_role(b"<msg><img/></msg>"), None);
}

#[test]
fn a_notice_summary_carries_the_name_and_size() {
    let app = crate::quotes::app_message(NOTICE).unwrap();
    let summary = serde_json::to_value(app.summary.unwrap()).unwrap();
    assert_eq!(
        summary,
        serde_json::json!({"kind":"file_upload","filename":"lab-report.bin","size":31457280})
    );
    assert_eq!(app.text.as_deref(), Some("[File uploading] lab-report.bin"));
    let unsized_notice = NOTICE.replace("\t\t\t<totallen>31457280</totallen>\n", "");
    let app = crate::quotes::app_message(&unsized_notice).unwrap();
    let summary = serde_json::to_value(app.summary.unwrap()).unwrap();
    assert_eq!(
        summary,
        serde_json::json!({"kind":"file_upload","filename":"lab-report.bin"})
    );
}

#[test]
fn a_handled_notice_is_dropped_only_for_its_own_sender_and_the_memory_stays_bounded() {
    let mut memory = UploadNoticeMemory::default();
    assert!(!memory.is_handled("a", "chat", 1, "wxid_a"));
    memory.remember_handled("a", "chat", 1, "wxid_a");
    memory.remember_handled("a", "chat", 1, "wxid_a");
    assert_eq!(memory.handled.len(), 1);
    // Another account, chat or sender has its own entries.
    assert!(!memory.is_handled("b", "chat", 1, "wxid_a"));
    assert!(!memory.is_handled("a", "other", 1, "wxid_a"));
    assert!(!memory.is_handled("a", "chat", 1, "wxid_b"));
    // A notice delivered again is dropped again.
    assert!(memory.is_handled("a", "chat", 1, "wxid_a"));
    assert!(memory.is_handled("a", "chat", 1, "wxid_a"));
    for notice in 0..(HANDLED_LIMIT as u64 + 10) {
        memory.remember_handled("a", "chat", notice, "wxid_a");
    }
    assert_eq!(memory.handled.len(), HANDLED_LIMIT);
    assert!(!memory.is_handled("a", "chat", 0, "wxid_a"));
    assert!(memory.is_handled("a", "chat", HANDLED_LIMIT as u64 + 9, "wxid_a"));
}

#[test]
fn a_batch_names_notices_only_while_it_is_applied() {
    let mut memory = UploadNoticeMemory::default();
    let named = BTreeSet::from([("chat".to_owned(), 7, "wxid_a".to_owned())]);
    memory.begin_batch("a", named);
    assert!(memory.named_in_batch("a", "chat", 7, "wxid_a"));
    assert!(!memory.named_in_batch("a", "chat", 7, "wxid_b"));
    assert!(!memory.named_in_batch("a", "chat", 8, "wxid_a"));
    assert!(!memory.named_in_batch("b", "chat", 7, "wxid_a"));
    memory.end_batch("a");
    assert!(!memory.named_in_batch("a", "chat", 7, "wxid_a"));
}

#[test]
fn a_recall_of_a_replaced_notice_reaches_its_file_for_300_seconds() {
    let mut memory = UploadNoticeMemory::default();
    memory.remember_redirect("a", "chat", 7, 8, 1_000);
    assert_eq!(memory.redirect("a", "chat", 7, 1_000), Some(8));
    assert_eq!(memory.redirect("a", "chat", 7, 1_300), Some(8));
    assert_eq!(memory.redirect("a", "other", 7, 1_000), None);
    assert_eq!(memory.redirect("a", "chat", 7, 1_301), None);
    // Expired redirects are dropped, not kept.
    assert!(memory.redirects.is_empty());
}
