use crate::moments_types::MomentCommentInput;
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::Core;
use anyhow::Result;
use base64::Engine;
use std::sync::{Arc, Mutex};
use wechat_protocol::moments::{MomentsSyncBatch, MomentsSyncCommand, SnsCommentInfo, SnsObject};
use wechat_protocol::{protobuf as p, AccountState};
use wechat_store::Store;

fn login_state() -> AccountState {
    let mut state = crate::runtime::tests::state();
    state.device.device_id = vec![b'A'; 16];
    state.own_username = "wxid_own".into();
    state.uin = 7;
    state.cookie = vec![1; 15];
    state.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(b"synthetic-a")),
        p::bytes(2, &p::buffer(b"synthetic-b")),
    ])
    .unwrap();
    state.key_info = vec![4; 180];
    state.database_password = vec![42; 32];
    state
}

#[derive(Default)]
struct ActionUpstream {
    asked: Mutex<Vec<MomentsRequest>>,
    detail: Mutex<Option<SnsObject>>,
    action_reply: Mutex<Option<SnsObject>>,
    sync_reply: Mutex<Option<MomentsSyncBatch>>,
}

impl crate::upstream::Upstream for ActionUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn moments(&self, _: &mut AccountState, request: &MomentsRequest) -> Result<MomentsReply> {
        self.asked.lock().unwrap().push(request.clone());
        match request {
            MomentsRequest::ObjectDetail(_) => Ok(MomentsReply::ObjectDetail(
                self.detail.lock().unwrap().clone().map(Box::new),
            )),
            MomentsRequest::Action(_) => Ok(MomentsReply::Action(
                self.action_reply.lock().unwrap().clone().map(Box::new),
            )),
            MomentsRequest::DeleteOwnPost(_) | MomentsRequest::Operation { .. } => {
                Ok(MomentsReply::Operation)
            }
            MomentsRequest::Sync(_) => Ok(MomentsReply::Sync(Box::new(
                self.sync_reply.lock().unwrap().clone().unwrap(),
            ))),
            _ => unreachable!(),
        }
    }
}

fn fixture(server: Arc<ActionUpstream>) -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, server).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temporary, core)
}

fn sample_object(id: u64, author: &str, comments: Vec<SnsCommentInfo>) -> SnsObject {
    let xml = format!(
        "<TimelineObject><username>{author}</username><contentDesc>hello</contentDesc>\
         <ContentObject><type>2</type></ContentObject></TimelineObject>"
    );
    SnsObject {
        id,
        username: author.into(),
        nickname: author.into(),
        create_time: 1_790_000_000,
        object_desc: xml.into_bytes(),
        comments,
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn like_comment_reply_delete_and_sync_work() {
    let server = Arc::new(ActionUpstream::default());
    let (_tmp, core) = fixture(server.clone());

    let post_id = 100_001_u64;
    let initial = sample_object(
        post_id,
        "wxid_friend",
        vec![SnsCommentInfo {
            username: "wxid_bob".into(),
            nickname: "Bob".into(),
            kind: 2,
            content: "hi".into(),
            comment_id: -7,
            ..Default::default()
        }],
    );
    let after_like = {
        let mut obj = initial.clone();
        obj.like_count = 1;
        obj.likes.push(SnsCommentInfo {
            username: "wxid_own".into(),
            nickname: "wxid_own".into(),
            kind: 1,
            ..Default::default()
        });
        obj
    };
    *server.detail.lock().unwrap() = Some(initial);
    *server.action_reply.lock().unwrap() = Some(after_like);

    let liked = core.like_moment("one", "100001").await.unwrap();
    assert_eq!(liked.likes.len(), 1);
    assert!(liked.liked_by_me);

    let replied = core
        .comment_moment(
            "one",
            "100001",
            MomentCommentInput {
                content: "reply!".into(),
                reply_to_comment_id: Some(-7),
            },
        )
        .await
        .unwrap();
    assert_eq!(replied.id, "100001");

    let unliked = core.unlike_moment("one", "100001").await.unwrap();
    assert_eq!(unliked.id, "100001");

    // Delete refuses foreign post
    assert!(core.delete_moment("one", "100001").await.is_err());

    // Delete succeeds on own post
    let own_id = 100_002_u64;
    *server.detail.lock().unwrap() = Some(sample_object(own_id, "wxid_own", vec![]));
    core.delete_moment("one", "100002").await.unwrap();

    // Sync decodes command 45 & 46 and merges cursor
    let action_bytes = p::message(&[
        p::bytes(1, b"wxid_bob"),
        p::bytes(2, b"wxid_own"),
        p::bytes(3, b"Bob"),
        p::bytes(4, b"Me"),
        p::uint(5, 1),
        p::uint(7, 1_790_000_010),
    ])
    .unwrap();
    let group_bytes = p::message(&[p::uint(1, own_id), p::bytes(3, &action_bytes)]).unwrap();
    let delta_key = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::message(&[p::uint(1, 1), p::uint(2, 9)]).unwrap()),
    ])
    .unwrap();
    *server.sync_reply.lock().unwrap() = Some(MomentsSyncBatch {
        prior_key: vec![],
        returned_key: delta_key.clone(),
        commands: vec![MomentsSyncCommand {
            id: 46,
            payload: group_bytes,
            raw: vec![],
        }],
        continuation_flags: Some(0),
        raw: vec![],
    });
    let sync_page = core.sync_moments("one", None).await.unwrap();
    assert_eq!(sync_page.events.len(), 1);
    assert_eq!(sync_page.events[0].from_user, "wxid_bob");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&sync_page.cursor)
            .unwrap(),
        delta_key
    );
}
