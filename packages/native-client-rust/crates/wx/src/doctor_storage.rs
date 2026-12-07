//! The storage check of `wx doctor`: the account sidecar's size, blocked sync
//! batches and work waiting for review.
use super::*;

const WARN_CONTROL_BYTES: i64 = 512 * 1024 * 1024;

pub(super) fn evaluate_live_storage(account_id: &str, usage: &Value, checks: &mut Vec<Check>) {
    let file_bytes = usage["fileBytes"].as_i64().unwrap_or(0);
    let free_bytes = usage["freeBytes"].as_i64().unwrap_or(0);
    let unresolved = &usage["unresolved"];
    let blocked = unresolved["syncBatchesBlocked"].as_i64().unwrap_or(0);
    let count = |key: &str| unresolved[key].as_i64().unwrap_or(0);
    let reviews = [
        ("sends", count("sendsNeedReview")),
        ("media jobs", count("mediaJobsNeedReview")),
        ("groups", count("groupMutationsNeedReview")),
        ("contacts", count("contactMutationsNeedReview")),
        ("recalls", count("recallsNeedReview")),
        ("forwards", count("messageForwardsNeedReview")),
        ("transfers", count("paymentActionsNeedReview")),
    ];
    let total_review: i64 = reviews.iter().map(|(_, n)| n).sum();

    let mut warnings = Vec::new();
    let mut next = Vec::new();
    if file_bytes >= WARN_CONTROL_BYTES {
        warnings.push(format!(
            "control.sqlite is large ({}, {} reclaimable free pages)",
            format_bytes(file_bytes.max(0) as u64),
            format_bytes(free_bytes.max(0) as u64)
        ));
        next.push(format!(
            "Inspect table sizes with `wx --account {account_id} store usage` while stopped."
        ));
    }
    if blocked > 0 {
        warnings.push(format!("{blocked} blocked sync batch(es)"));
        next.push(format!(
            "Inspect blocked controls with `wx --account {account_id} store usage` or upgrade wx."
        ));
    }
    if total_review > 0 {
        let kinds: Vec<String> = reviews
            .iter()
            .map(|(kind, n)| format!("{kind}: {n}"))
            .collect();
        warnings.push(format!(
            "{total_review} item(s) in needs_review ({})",
            kinds.join(", ")
        ));
        next.push(
            "Check the chat or transfer on your phone before retrying anything in needs_review."
                .into(),
        );
    }

    if !warnings.is_empty() {
        checks.push(Check::warn(
            format!("account.{account_id}.storage"),
            format!(
                "Account {account_id} control.sqlite ({}): {}",
                format_bytes(file_bytes.max(0) as u64),
                warnings.join("; ")
            ),
            Some(next.join(" ")),
        ));
    } else {
        checks.push(Check::ok(
            format!("account.{account_id}.storage"),
            format!(
                "Account {account_id} control.sqlite {}, 0 blocked sync batches, 0 needs_review items",
                format_bytes(file_bytes.max(0) as u64)
            ),
        ));
    }
}
