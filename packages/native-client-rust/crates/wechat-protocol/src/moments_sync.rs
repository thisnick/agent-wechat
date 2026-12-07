//! Account-scoped Moments sync receipts. Reading a batch never commits a cursor.
use super::{ret, scalar32, text, MAX_BODY};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Result};
use std::collections::BTreeMap;

const MAX_KEY: usize = 65536;
const MAX_COMMANDS: usize = 4096;
/// Selector used for the ordinary Moments sync task, not its scheduler task ID.
pub const MOMENTS_SYNC_SELECTOR: u32 = 0x100;

/// One command in wire order, including unsupported command kinds.
#[derive(Clone)]
pub struct MomentsSyncCommand {
    /// Signed command identifier; 45 carries an object and 46 an action group.
    pub id: i32,
    /// Inner payload, with exactly one length-checked buffer wrapper removed.
    pub payload: Vec<u8>,
    /// Exact command envelope, including unrecognized fields.
    pub raw: Vec<u8>,
}

/// A received action group, before notification filtering or deduplication.
pub struct MomentsSyncActionGroup {
    /// Full unsigned object identifier in decimal.
    pub object_id: String,
    /// The primary action, without treating a reference action as a second event.
    pub action: MomentsSyncAction,
    /// Optional referenced action bytes, retained separately.
    pub reference: Option<Vec<u8>>,
    /// Complete group bytes, including unrecognized extensions.
    pub raw: Vec<u8>,
}

/// Fields from a received primary action. They are data, not authorization.
pub struct MomentsSyncAction {
    /// Acting account identifier.
    pub from_username: String,
    /// Target account identifier; not necessarily the post's publisher.
    pub to_username: String,
    /// Reported sender nickname.
    pub from_nickname: String,
    /// Reported target nickname.
    pub to_nickname: String,
    /// Reported action kind: 1 is a like, 2 a comment, 5 a mention. Unknown kinds stay intact.
    pub kind: u32,
    /// Optional server-supplied creation seconds.
    pub created_at: Option<u32>,
    /// Ordinary comment text, if present.
    pub content: String,
    /// Referenced parent comment ID when this action is a reply.
    pub reply_comment_id: Option<i32>,
    /// Server-assigned comment ID for this action, if present.
    pub comment_id: Option<i32>,
    /// Exact action bytes, including all identifiers and extensions.
    pub raw: Vec<u8>,
}

fn decode_action(raw: &[u8]) -> Result<MomentsSyncAction> {
    let fields = p::decode(raw)?;
    let from_username = text(&fields, 1, 1024)?;
    let to_username = text(&fields, 2, 1024)?;
    let from_nickname = text(&fields, 3, 1024)?;
    let to_nickname = text(&fields, 4, 1024)?;
    let kind = scalar32(&fields, 5)?.ok_or_else(|| anyhow::anyhow!("Missing action kind"))?;
    ensure!(!from_username.is_empty(), "Missing Moments action sender");
    let reply_comment_id = match p::optional(&fields, 9)? {
        Some(p::Value::Varint(v)) => i32::try_from(*v as i64).ok().filter(|v| *v != 0),
        None => match p::optional(&fields, 12)? {
            Some(p::Value::Varint(v)) => i32::try_from(*v as i64).ok().filter(|v| *v != 0),
            _ => None,
        },
        _ => anyhow::bail!("Invalid Moments reply comment ID"),
    };
    let comment_id = match p::optional(&fields, 10)? {
        Some(p::Value::Varint(v)) => i32::try_from(*v as i64).ok().filter(|v| *v != 0),
        None => match p::optional(&fields, 13)? {
            Some(p::Value::Varint(v)) => i32::try_from(*v as i64).ok().filter(|v| *v != 0),
            _ => None,
        },
        _ => anyhow::bail!("Invalid Moments comment ID"),
    };
    Ok(MomentsSyncAction {
        from_username,
        to_username,
        from_nickname,
        to_nickname,
        kind,
        created_at: scalar32(&fields, 7)?,
        content: text(&fields, 8, 65536)?,
        reply_comment_id,
        comment_id,
        raw: raw.to_vec(),
    })
}

impl MomentsSyncActionGroup {
    /// Decode the optional referenced action (`SnsActionGroup` field 4), if present.
    pub fn reference_action(&self) -> Result<Option<MomentsSyncAction>> {
        self.reference.as_deref().map(decode_action).transpose()
    }
}

impl MomentsSyncCommand {
    /// Parse command 46 without discarding unsupported payloads. A malformed
    /// known payload is an error, but the enclosing receipt remains available.
    /// This does not decide unread state, ownership, event novelty or delivery.
    pub fn action_group(&self) -> Result<Option<MomentsSyncActionGroup>> {
        if self.id != 46 {
            return Ok(None);
        }
        ensure!(
            self.payload.len() <= MAX_BODY,
            "Moments action group too large"
        );
        let group = p::decode(&self.payload)?;
        let object_id = p::scalar(&group, 1)?;
        ensure!(object_id != 0, "Missing Moments action object");
        let raw = p::data(&group, 3)?;
        let action = decode_action(raw)?;
        Ok(Some(MomentsSyncActionGroup {
            object_id: object_id.to_string(),
            action,
            reference: p::optional_data(&group, 4)?.map(Vec::from),
            raw: self.payload.clone(),
        }))
    }

    /// Parse command 45 (`SnsObject`) without discarding unsupported payloads.
    pub fn object(&self, own: &str) -> Result<Option<crate::moments::MomentPost>> {
        if self.id != 45 {
            return Ok(None);
        }
        crate::moments::decode_post(&self.payload, own).map(Some)
    }
}

/// Validated sync container, not a cursor acknowledgement. The host must retain
/// this account/generation-scoped raw receipt and process or retain every command
/// before atomically committing a merged cursor. Never reuse the chat SyncKey.
pub struct MomentsSyncBatch {
    /// Input cursor before this RPC, independent of the chat and timeline keys.
    pub prior_key: Vec<u8>,
    /// Returned inner key bytes. This may be a delta, not a replacement cursor.
    pub returned_key: Vec<u8>,
    /// Ordered commands, including unknown kinds and duplicates.
    pub commands: Vec<MomentsSyncCommand>,
    /// Optional response scalar, retained without inventing a polling rule.
    pub continuation_flags: Option<u32>,
    /// Exact successful response, including unknown outer fields.
    pub raw: Vec<u8>,
}

impl MomentsSyncBatch {
    /// Compute a candidate key only. No disk write, event acknowledgement, actor
    /// state mutation, automatic polling or response replay is performed.
    pub fn merged_key(&self) -> Result<Vec<u8>> {
        merge_moments_sync_key(&self.prior_key, &self.returned_key)
    }
}

/// Wire encoding variant for `SnsSyncRequest` (`mmsnssync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MomentsSyncWireMode {
    /// Standard field order with empty key buffer.
    #[default]
    StandardEmptyKey,
    /// Standard field order with count-zero key buffer.
    StandardCountZeroKey,
    /// Swapped field order with empty key buffer.
    SwappedEmptyKey,
    /// Swapped field order with count-zero key buffer.
    SwappedCountZeroKey,
}

/// Build a single ordinary sync read with an explicit wire layout.
pub fn moments_sync_request_with_mode(
    state: &AccountState,
    key: &[u8],
    mode: MomentsSyncWireMode,
) -> Result<Vec<u8>> {
    ensure!(key.len() <= MAX_KEY, "Moments sync key too large");
    crate::ordinary_identity(&state.own_username)?;
    let key_bytes: &[u8] = if key.is_empty() {
        match mode {
            MomentsSyncWireMode::StandardEmptyKey | MomentsSyncWireMode::SwappedEmptyKey => &[],
            MomentsSyncWireMode::StandardCountZeroKey
            | MomentsSyncWireMode::SwappedCountZeroKey => &[0x08, 0x00],
        }
    } else {
        key
    };
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
    match mode {
        MomentsSyncWireMode::StandardEmptyKey | MomentsSyncWireMode::StandardCountZeroKey => {
            p::message(&[
                p::bytes(1, &base),
                p::uint(2, MOMENTS_SYNC_SELECTOR.into()),
                p::bytes(3, &p::buffer(key_bytes)),
            ])
        }
        MomentsSyncWireMode::SwappedEmptyKey | MomentsSyncWireMode::SwappedCountZeroKey => {
            p::message(&[
                p::bytes(1, &base),
                p::bytes(2, &p::buffer(key_bytes)),
                p::uint(3, MOMENTS_SYNC_SELECTOR.into()),
            ])
        }
    }
}

/// Build a single ordinary sync read.
/// The caller owns account/generation admission and storage of the input key.
pub fn moments_sync_request(state: &AccountState, key: &[u8]) -> Result<Vec<u8>> {
    moments_sync_request_with_mode(state, key, MomentsSyncWireMode::StandardEmptyKey)
}

/// Validate the entire command container before returning its raw receipt.
/// Known command payloads are parsed separately so an unsupported extension
/// cannot silently disappear when a cursor is advanced.
pub fn decode_moments_sync(input: &[u8], prior_key: &[u8]) -> Result<MomentsSyncBatch> {
    ensure!(input.len() <= MAX_BODY, "Moments sync response too large");
    ensure!(prior_key.len() <= MAX_KEY, "Moments sync key too large");
    let fields = p::decode(input)?;
    ret(&fields)?;
    let mut commands = Vec::new();
    if let Some(list_raw) = p::optional_data(&fields, 2)? {
        let list = p::decode(list_raw)?;
        let count = usize::try_from(p::scalar(&list, 1)?)?;
        ensure!(count <= MAX_COMMANDS, "Moments sync command limit");
        for field in list.iter().filter(|f| f.number == 2) {
            let p::Value::Bytes(raw) = &field.value else {
                anyhow::bail!("Invalid Moments command envelope");
            };
            ensure!(commands.len() < count, "Moments sync count mismatch");
            let envelope = p::decode(raw)?;
            commands.push(MomentsSyncCommand {
                id: i32::try_from(p::scalar(&envelope, 1)? as i64)?,
                payload: p::unbuffer(p::data(&envelope, 2)?)?,
                raw: raw.clone(),
            });
        }
        ensure!(commands.len() == count, "Moments sync count mismatch");
    }
    let returned_key = match p::optional_data(&fields, 4)? {
        Some(raw_key) => p::unbuffer(raw_key)?,
        None => Vec::new(),
    };
    ensure!(returned_key.len() <= MAX_KEY, "Moments sync key too large");
    Ok(MomentsSyncBatch {
        prior_key: prior_key.to_vec(),
        returned_key,
        commands,
        continuation_flags: scalar32(&fields, 3)?,
        raw: input.to_vec(),
    })
}

fn key_pairs(input: &[u8]) -> Result<BTreeMap<u32, u32>> {
    ensure!(input.len() <= MAX_KEY, "Moments sync key too large");
    let fields = p::decode(input)?;
    ensure!(
        fields.iter().all(|f| matches!(f.number, 1 | 2)),
        "Unsupported Moments key extension"
    );
    let count = usize::try_from(p::scalar(&fields, 1)?)?;
    ensure!(count <= 256, "Moments key pair limit");
    let mut pairs = BTreeMap::new();
    for field in fields.iter().filter(|f| f.number == 2) {
        let p::Value::Bytes(raw) = &field.value else {
            anyhow::bail!("Invalid Moments key pair");
        };
        let pair = p::decode(raw)?;
        ensure!(
            pair.iter().all(|f| matches!(f.number, 1 | 2)),
            "Unsupported Moments key pair extension"
        );
        let key = u32::try_from(p::scalar(&pair, 1)?)?;
        let value = u32::try_from(p::scalar(&pair, 2)?)?;
        ensure!(
            pairs.insert(key, value).is_none(),
            "Duplicate Moments key pair"
        );
    }
    ensure!(pairs.len() == count, "Moments key count mismatch");
    Ok(pairs)
}

/// Merge supported count1/pairs2 keys by unsigned key, taking the maximum u32
/// value for each pair and serializing in key order. Empty returned bytes retain
/// the prior key; a first valid key is preserved verbatim. Reject unsupported
/// extensions rather than dropping them. The caller still owns the raw receipt
/// if this conservative merge fails; never reset a key on a parse failure.
pub fn merge_moments_sync_key(prior: &[u8], returned: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        prior.len() <= MAX_KEY && returned.len() <= MAX_KEY,
        "Moments sync key too large"
    );
    if returned.is_empty() {
        return Ok(prior.to_vec());
    }
    let delta = key_pairs(returned)?;
    if prior.is_empty() {
        return Ok(returned.to_vec());
    }
    let mut pairs = key_pairs(prior)?;
    for (key, value) in delta {
        pairs
            .entry(key)
            .and_modify(|old| *old = (*old).max(value))
            .or_insert(value);
    }
    ensure!(pairs.len() <= 256, "Moments key pair limit");
    let mut fields = vec![p::uint(1, pairs.len() as u64)];
    for (key, value) in pairs {
        fields.push(p::bytes(
            2,
            &p::message(&[p::uint(1, key.into()), p::uint(2, value.into())])?,
        ));
    }
    p::message(&fields)
}
