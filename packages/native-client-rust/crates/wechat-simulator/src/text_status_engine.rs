//! Synthetic personal 24-hour text status state for the local simulator.
use anyhow::Result;
use rusqlite::{params, Connection};
use wechat_protocol::text_status::{
    PublishTextStatusInput, TextStatusEntry, TextStatusIcon, TextStatusIconCatalog,
    TextStatusIconGroup, TextStatusVisibility, DEFAULT_BACKGROUND_ID, TEXT_STATUS_DURATION_SECS,
};

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS own_text_statuses(
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            account TEXT NOT NULL,
            status_id TEXT NOT NULL UNIQUE,
            icon_id TEXT NOT NULL,
            icon_label TEXT NOT NULL,
            text TEXT NOT NULL,
            visibility_json TEXT NOT NULL,
            create_time INTEGER NOT NULL,
            expire_time INTEGER NOT NULL,
            background_id TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn icon(id: &str, label: &str, group_id: &str, group_name: &str) -> TextStatusIcon {
    TextStatusIcon {
        id: id.into(),
        label: label.into(),
        group_id: group_id.into(),
        group_name: group_name.into(),
    }
}

pub(super) fn icons() -> TextStatusIconCatalog {
    TextStatusIconCatalog {
        groups: vec![
            TextStatusIconGroup {
                id: "1".into(),
                name: "Feelings".into(),
                icons: vec![
                    icon("1000", "Happy", "1", "Feelings"),
                    icon("1001", "Calm", "1", "Feelings"),
                    icon("1002", "Energized", "1", "Feelings"),
                    icon("1003", "Tired", "1", "Feelings"),
                ],
            },
            TextStatusIconGroup {
                id: "2".into(),
                name: "Work & Study".into(),
                icons: vec![
                    icon("1012", "Working hard", "2", "Work & Study"),
                    icon("1019", "In a meeting", "2", "Work & Study"),
                    icon("1022", "Studying", "2", "Work & Study"),
                    icon("1021", "Busy", "2", "Work & Study"),
                ],
            },
            TextStatusIconGroup {
                id: "3".into(),
                name: "Activities".into(),
                icons: vec![
                    icon("1011", "Coffee", "3", "Activities"),
                    icon("1008", "Listening to music", "3", "Activities"),
                    icon("1010", "Workout", "3", "Activities"),
                    icon("1020", "On the way", "3", "Activities"),
                ],
            },
            TextStatusIconGroup {
                id: "4".into(),
                name: "Breaks".into(),
                icons: vec![
                    icon("1018", "Taking a break", "4", "Breaks"),
                    icon("1007", "Sleeping", "4", "Breaks"),
                    icon("1026", "Do not disturb", "4", "Breaks"),
                ],
            },
            TextStatusIconGroup {
                id: "8".into(),
                name: "More".into(),
                icons: vec![icon("userdefine", "Other", "8", "More")],
            },
        ],
    }
}

pub(super) fn histories(
    db: &Connection,
    account: &str,
    limit: u32,
) -> Result<Vec<TextStatusEntry>> {
    let mut stmt = db.prepare(
        "SELECT status_id, icon_id, icon_label, text, visibility_json,
                create_time, expire_time, background_id
         FROM own_text_statuses
         WHERE account=?1
         ORDER BY seq DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![account, i64::from(limit.clamp(1, 100))], |r| {
        let vis_raw: String = r.get(4)?;
        let visibility = serde_json::from_str::<TextStatusVisibility>(&vis_raw)
            .unwrap_or(TextStatusVisibility::Everyone);
        Ok(TextStatusEntry {
            status_id: r.get(0)?,
            icon_id: r.get(1)?,
            icon_label: r.get(2)?,
            text: r.get(3)?,
            visibility,
            create_time: r.get::<_, i64>(5)? as u32,
            expire_time: r.get::<_, i64>(6)? as u32,
            background_id: r.get(7)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

pub(super) fn publish(
    db: &Connection,
    account: &str,
    input: &PublishTextStatusInput,
) -> Result<TextStatusEntry> {
    let now = input.now_unix;
    db.execute(
        "UPDATE own_text_statuses SET expire_time = create_time
         WHERE account=?1 AND expire_time > ?2",
        params![account, i64::from(now)],
    )?;
    let next_num: i64 = db
        .query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM own_text_statuses",
            [],
            |r| r.get(0),
        )
        .unwrap_or(1);
    let status_id = format!("v2_sim_status_{next_num}");
    let expire_time = now.saturating_add(TEXT_STATUS_DURATION_SECS);
    let background_id = input
        .background_id
        .clone()
        .unwrap_or_else(|| DEFAULT_BACKGROUND_ID.to_owned());
    let vis_json = serde_json::to_string(&input.visibility)?;
    db.execute(
        "INSERT INTO own_text_statuses(
            account, status_id, icon_id, icon_label, text,
            visibility_json, create_time, expire_time, background_id
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            account,
            status_id,
            input.icon_id,
            input.icon_label,
            input.text,
            vis_json,
            i64::from(now),
            i64::from(expire_time),
            background_id,
        ],
    )?;
    Ok(TextStatusEntry {
        status_id,
        icon_id: input.icon_id.clone(),
        icon_label: input.icon_label.clone(),
        text: input.text.clone(),
        visibility: input.visibility.clone(),
        create_time: now,
        expire_time,
        background_id,
    })
}

pub(super) fn clear(db: &Connection, account: &str, status_id: &str) -> Result<()> {
    db.execute(
        "UPDATE own_text_statuses SET expire_time = create_time
         WHERE account=?1 AND status_id=?2",
        params![account, status_id],
    )?;
    Ok(())
}
