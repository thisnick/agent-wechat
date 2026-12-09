//! The hub's Moments requests, sent to the synthetic service as
//! [`MomentsRpc`]. It answers posting, deleting and the reads around them;
//! other Moments requests give `unsupported_simulator_operation`.
use super::*;
use wechat_core::moments_upstream::{MomentsReply, MomentsRequest};
use wechat_protocol::moments::{ObjectOp, SnsObject, TimelinePage, UserPage, UserPageStatus};

fn object(moment: SimMoment) -> SnsObject {
    SnsObject {
        id: moment.id,
        username: moment.username,
        create_time: moment.create_time,
        object_desc: moment.xml.into_bytes(),
        ..Default::default()
    }
}

fn objects(moments: Vec<SimMoment>) -> Vec<SnsObject> {
    moments.into_iter().map(object).collect()
}

pub(super) fn request(
    upstream: &SimulatorUpstream,
    state: &AccountState,
    request: &MomentsRequest,
) -> Result<MomentsReply> {
    let session = upstream.session(state)?;
    let call = |request: MomentsRpc| Request::Moments {
        session: session.clone(),
        request,
    };
    Ok(match request {
        MomentsRequest::Post(post) => {
            // The `ObjectDesc` the native client sends for this post.
            let xml =
                wechat_protocol::moments::post_timeline_object(&post.object, &post.visibility)?;
            let stored: SimMoment = upstream.rpc(&call(MomentsRpc::Post {
                client_id: post.client_id.clone(),
                create_time: post.object.create_time,
                xml,
            }))?;
            MomentsReply::Posted(Box::new(object(stored)))
        }
        MomentsRequest::ObjectOp(id, ObjectOp::Delete) => {
            let _: serde_json::Value = upstream.rpc(&call(MomentsRpc::Delete { id: *id }))?;
            MomentsReply::ObjectOpDone
        }
        // Other post operations are not answered here.
        MomentsRequest::ObjectOp(..) => bail!(wechat_error::codes::UNSUPPORTED_SIMULATOR_OPERATION),
        MomentsRequest::Timeline(read) => {
            let page: Vec<SimMoment> = upstream.rpc(&call(MomentsRpc::Feed {
                max_id: read.max_id,
            }))?;
            MomentsReply::Timeline(TimelinePage {
                objects: objects(page),
                ..Default::default()
            })
        }
        MomentsRequest::UserPage(read) => {
            let page: Vec<SimMoment> = upstream.rpc(&call(MomentsRpc::Album {
                username: read.username.clone(),
                max_id: read.max_id,
            }))?;
            let status = if page.is_empty() {
                UserPageStatus::End
            } else {
                UserPageStatus::More
            };
            MomentsReply::UserPage(UserPage {
                objects: objects(page),
                status,
                ..Default::default()
            })
        }
        MomentsRequest::ObjectDetail(id) => {
            let found: Option<SimMoment> = upstream.rpc(&call(MomentsRpc::Detail { id: *id }))?;
            MomentsReply::ObjectDetail(found.map(|m| Box::new(object(m))))
        }
        MomentsRequest::CdnRoutes => bail!(wechat_error::codes::UNSUPPORTED_SIMULATOR_OPERATION),
    })
}
