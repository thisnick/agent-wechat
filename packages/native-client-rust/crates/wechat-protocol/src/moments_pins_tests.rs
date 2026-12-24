//! Pins and pinned posts. The replies are written by hand from the official
//! Linux client's field tables; the empty pin reply is in the shape a live
//! request returned.
use super::tests::{hex, state, OBJECT};
use super::*;

const ID: u64 = 9_305_357_566_071_262_703; // Above 2^63.

fn after_base(request: &[u8]) -> &[u8] {
    assert_eq!(request[0], 0x0a, "field 1 first");
    let mut offset = 1;
    let len = crate::protobuf::read_varint(request, &mut offset).unwrap() as usize;
    &request[offset + len..]
}

/// `OBJECT` as a length-delimited field with this tag.
fn object_field(tag: &str) -> Vec<u8> {
    let len = crate::protobuf::varint(OBJECT.len() as u64 / 2);
    [hex(tag), len, hex(OBJECT)].concat()
}

#[test]
fn a_pin_names_the_post_and_one_to_pin_or_two_to_unpin() {
    // 2 the post's ID; 3 the operation.
    let pin = pin_request(&state(), ID, true).unwrap();
    assert_eq!(after_base(&pin), hex("10ef9bafcdf8acd19181011801"));
    let unpin = pin_request(&state(), ID, false).unwrap();
    assert_eq!(after_base(&unpin), hex("10ef9bafcdf8acd19181011802"));
    assert!(pin_request(&state(), 0, true).is_err());
    // {1 BaseResponse {1 Ret 0, 2 ErrMsg {1 ""}}}.
    decode_pin(&hex("0a06080012020a00")).unwrap();
    let error = decode_pin(&hex("0a0b08f3ffffffffffffffff01")).unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        -13
    );
    for raw in ["", "ff"] {
        let error = decode_pin(&hex(raw)).unwrap_err();
        assert_eq!(error.to_string(), "moments_reply_invalid", "{raw}");
    }
}

#[test]
fn a_pinned_posts_page_carries_posts_and_two_cursors() {
    let request = pinned_request(&state(), "wxid_author", ID).unwrap();
    // 2 UserName "wxid_author"; 3 the cursor.
    assert_eq!(
        after_base(&request),
        hex("120b777869645f617574686f7218ef9bafcdf8acd1918101")
    );
    assert!(pinned_request(&state(), "", 0).is_err());
    // {1 BaseResponse {1 Ret 0}, 2 the object, 2 an object with only its ID
    // before a field that cannot be read, 3 ContinueId 1234567, 4 next 5}.
    let raw = [
        hex("0a020800"),
        object_field("12"),
        hex("1203080722"),
        hex("1887ad4b2005"),
    ]
    .concat();
    let page = decode_pinned(&raw).unwrap();
    assert_eq!(page.objects.len(), 1);
    assert_eq!((page.objects[0].id, page.objects[0].is_top), (ID, 1));
    assert_eq!((page.continue_id, page.next), (1_234_567, 5));
    assert_eq!(page.skipped.len(), 1);
    assert_eq!(page.skipped[0].id, Some(7));
    // An empty list ends at once.
    let page = decode_pinned(&hex("0a020800")).unwrap();
    assert!(page.objects.is_empty());
    assert_eq!((page.continue_id, page.next), (0, 0));
    let error = decode_pinned(&hex("0a020801")).err().unwrap();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        1
    );
}

#[test]
fn an_album_reply_carries_its_pinned_posts() {
    // {1 BaseResponse {1 Ret 0}, 4 the object, 19 the object, 20 next 5}.
    let raw = [
        hex("0a020800"),
        object_field("22"),
        object_field("9a01"),
        hex("a00105"),
    ]
    .concat();
    assert_eq!(decode_user_page(&raw).unwrap().objects.len(), 1);
    let pinned = decode_user_page_pinned(&raw).unwrap();
    assert_eq!((pinned.objects.len(), pinned.objects[0].id), (1, ID));
    assert_eq!((pinned.continue_id, pinned.next), (0, 5));
    // Pinned posts alone do not make a page with more posts.
    let raw = [hex("0a020800"), object_field("9a01")].concat();
    assert_eq!(decode_user_page(&raw).unwrap().status, UserPageStatus::End);
    let pinned = decode_user_page_pinned(&raw).unwrap();
    assert_eq!((pinned.objects.len(), pinned.next), (1, 0));
    // A refusal is not an empty list.
    let error = decode_user_page_pinned(&hex("0a020801")).err().unwrap();
    let refused = error.downcast_ref::<crate::ServiceRejected>().unwrap();
    assert_eq!(refused.code, 1);
}
