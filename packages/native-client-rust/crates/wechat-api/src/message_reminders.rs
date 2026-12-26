//! Reminders about chat messages, which WeChat keeps for the account.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use axum::routing::delete;
use wechat_core::{
    MessageReminder, MessageReminderList, MessageReminderRemoval, MessageReminderRequest,
};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/message-reminders", get(list).post(add))
        .api_route("/v1/accounts/{a}/message-reminders/{id}", delete(remove))
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/message-reminders",
        id: "messageReminders",
        tag: "messages",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("MessageReminderList"),
        status: 200,
        sdk: &[("response", "MessageReminderList")],
        summary: "Ask WeChat for the message reminders that haven't fired yet, set from any device, soonest first. Nothing is stored.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/message-reminders",
        id: "addMessageReminder",
        tag: "messages",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("MessageReminderRequest"),
        query: Body::None,
        response: Body::Type("MessageReminder"),
        status: 200,
        sdk: &[("request", "MessageReminderRequest"), ("response", "MessageReminder")],
        summary: "Set a reminder for a saved message, more than five minutes ahead. Only this account sees it. Each request sets another reminder, so after an unclear error, list the reminders before trying again.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/message-reminders/{id}",
        id: "removeMessageReminder",
        tag: "messages",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("MessageReminderRemoval"),
        status: 200,
        sdk: &[("response", "MessageReminderRemoval")],
        summary: "Remove one message reminder by its ID.",
    },
];

async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<MessageReminderList>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.message_reminders(&a).await?))
}

async fn add(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(request): Json<MessageReminderRequest>,
) -> ApiResult<Json<MessageReminder>> {
    c.require(Some(&a), "admin")?;
    Ok(Json(app.core.add_message_reminder(&a, &request).await?))
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<MessageReminderRemoval>> {
    c.require(Some(&a), "admin")?;
    Ok(Json(app.core.remove_message_reminder(&a, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    #[tokio::test]
    async fn reminders_need_their_scope_a_valid_time_and_a_signed_in_account() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(Core::new(store, None).unwrap(), owner);
        let send = async |token: &str, method: &str, path: &str, body: String| {
            let request = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            let response: axum::response::Response = app.clone().oneshot(request).await.unwrap();
            let status = response.status().as_u16();
            let body = to_bytes(response.into_body(), 65_536).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            (status, body)
        };
        let issue = r#"{"name":"reader","accounts":["one"],"scopes":["read"]}"#;
        let (_, issued) = send(owner, "POST", "/v1/tokens", issue.into()).await;
        let reader = issued["token"].as_str().unwrap();
        let path = "/v1/accounts/one/message-reminders";
        let item = "/v1/accounts/one/message-reminders/1@nrid";
        let message = json!({"database":"message_0.db","table":"Msg_a","localId":"1"}).to_string();
        let message = format!(
            "msg_{}",
            base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, message)
        );
        let add = |at: &str| json!({"messageId": message, "remindAt": at}).to_string();
        let good = add("2100-01-01T00:00:00Z");
        for (token, method, path, body, status, code) in [
            (reader, "POST", path, good.clone(), 403, "forbidden"),
            (reader, "DELETE", item, String::new(), 403, "forbidden"),
            (reader, "GET", path, String::new(), 409, "auth_required"),
            (owner, "POST", path, good, 409, "auth_required"),
            (owner, "DELETE", item, String::new(), 409, "auth_required"),
            (
                owner,
                "POST",
                path,
                add("2020-01-01T00:00:00Z"),
                400,
                "invalid_reminder_time",
            ),
            (
                owner,
                "POST",
                path,
                add("tomorrow"),
                400,
                "invalid_reminder_time",
            ),
        ] {
            let (got, reply) = send(token, method, path, body).await;
            let error = reply["error"]["code"].as_str();
            assert_eq!((got, error), (status, Some(code)), "{method} {reply}");
        }
    }

    #[test]
    fn due_reminder_contract_is_additive_and_typed() {
        let mut value = json!({
            "id": "rem_1",
            "accountId": "a",
            "threadId": "gh_245d55d57927",
            "serverId": "42",
            "senderId": "gh_245d55d57927",
            "type": 49,
            "appMessageType": 5,
            "direction": "incoming",
            "body": "[Notification] WeChat Reminders\nPick up keys",
            "createdAt": null,
            "mentions": {"state":"unknown","userIds":[],"self":null,"all":null,"source":null},
            "version": "v",
            "media": []
        });
        let without: crate::contracts::NativeMessage =
            serde_json::from_value(value.clone()).unwrap();
        assert!(without.reminder.is_none());
        assert!(serde_json::to_value(&without)
            .unwrap()
            .get("reminder")
            .is_none());

        value["reminder"] = json!({
            "threadId": "wxid_peer",
            "serverId": "9007199254740993",
            "messageId": "msg_opaque",
            "threadName": "Alice",
            "text": "Pick up keys",
            "scheduledTime": "2026-12-25 19:06"
        });
        let with: crate::contracts::NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(with).unwrap()["reminder"],
            value["reminder"]
        );

        value["reminder"]["serverId"] = json!(9007199254740993u64);
        assert!(serde_json::from_value::<crate::contracts::NativeMessage>(value).is_err());

        let generated = crate::contracts::typescript();
        assert!(generated.contains("export type DueMessageReminder ="));
        assert!(generated.contains("reminder?: DueMessageReminder"));
    }
}
