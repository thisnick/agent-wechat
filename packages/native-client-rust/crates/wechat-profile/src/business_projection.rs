use super::*;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusinessContactProjection {
    pub service_type: i32,
    pub accept_type: i32,
    pub child_type: i32,
    pub brand_flag: u32,
    pub home_url: String,
    pub external_info: String,
    pub brand_info: String,
    pub brand_icon_url: String,
    pub brand_list: String,
    pub belong: String,
}

pub(crate) fn checked_identity(
    connection: &Connection,
    table: &str,
    id: i64,
    username: &str,
) -> Result<bool> {
    let mut statement = connection.prepare(&format!(
        "SELECT id,username FROM {} WHERE id=?1 OR username=?2 LIMIT 3",
        quote_identifier(table)
    ))?;
    let rows = statement
        .query_map(params![id, username], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    match rows.as_slice() {
        [] => Ok(false),
        [(stored_id, stored_name)] if *stored_id == id && stored_name == username => Ok(true),
        _ => Err(ProfileError::InvalidMetadata),
    }
}

pub(crate) fn business_fields(username: &str, business: &BusinessContactProjection) -> RawFields {
    let mut fields = RawFields::new();
    fields.insert("username".into(), SqlValue::Text(username.to_owned()));
    for (name, value) in [
        ("type", i64::from(business.service_type)),
        ("accept_type", i64::from(business.accept_type)),
        ("child_type", i64::from(business.child_type)),
        ("brand_flag", i64::from(business.brand_flag)),
    ] {
        fields.insert(name.into(), SqlValue::Integer(value.to_string()));
    }
    for (name, value) in [
        ("home_url", &business.home_url),
        ("external_info", &business.external_info),
        ("brand_info", &business.brand_info),
        ("brand_icon_url", &business.brand_icon_url),
        ("brand_list", &business.brand_list),
        ("belong", &business.belong),
    ] {
        fields.insert(name.into(), SqlValue::Text(value.clone()));
    }
    fields.insert("version".into(), SqlValue::Integer("0".into()));
    fields.insert("sync_version".into(), SqlValue::Text(String::new()));
    fields.insert("ext_buffer".into(), SqlValue::Blob(STANDARD.encode([])));
    fields
}

#[cfg(test)]
#[path = "business_projection/tests.rs"]
mod tests;
