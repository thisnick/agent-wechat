//! Static location pins (message type 48), read from the message XML without
//! contacting a map service or joining the separate live-location protocol.

/// A static location pin as sent. The coordinates are not converted and their
/// coordinate system is not established.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StaticLocation {
    /// Latitude in degrees, from -90 to 90 (`x`).
    pub latitude: f64,
    /// Longitude in degrees, from -180 to 180 (`y`).
    pub longitude: f64,
    /// Place name supplied with the pin (`poiname`).
    pub name: Option<String>,
    /// Address text supplied with the pin (`label`).
    pub address: Option<String>,
    /// Map scale value supplied with the pin (`scale`).
    pub scale: Option<i32>,
    /// Map type text supplied with the pin (`maptype`).
    pub map_type: Option<String>,
    /// Place identifier supplied with the pin (`poiid`).
    pub poi_id: Option<String>,
}

/// Read one static pin from a type-48 message body, after any group sender
/// prefix has been removed. None for live-location messages, ambiguous XML,
/// invalid coordinates or oversized input.
pub fn parse_static_location(content: &str) -> Option<StaticLocation> {
    if content.len() > 256 * 1024
        || content.to_ascii_uppercase().contains("<!DOCTYPE")
        || content.to_ascii_uppercase().contains("<!ENTITY")
    {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    if doc
        .descendants()
        .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    let root = doc.root_element();
    if root.tag_name().name() != "msg" || root.tag_name().namespace().is_some() {
        return None;
    }
    let pin = crate::xml_read::only_child(root, "location")?;
    if pin.children().any(|n| n.is_element()) || pin.attributes().any(|a| a.namespace().is_some()) {
        return None;
    }
    let latitude = pin.attribute("x")?.parse::<f64>().ok()?;
    let longitude = pin.attribute("y")?.parse::<f64>().ok()?;
    if !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
    {
        return None;
    }
    let text = |key, max| -> Option<Option<String>> {
        let value = pin.attribute(key).unwrap_or("").trim();
        if value.len() > max || value.chars().any(char::is_control) {
            return None;
        }
        Some((!value.is_empty()).then(|| value.to_owned()))
    };
    Some(StaticLocation {
        latitude,
        longitude,
        name: text("poiname", 4096)?,
        address: text("label", 4096)?,
        scale: pin
            .attribute("scale")
            .filter(|s| !s.is_empty())
            .map(str::parse)
            .transpose()
            .ok()?,
        map_type: text("maptype", 1024)?,
        poi_id: text("poiid", 1024)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const PIN: &str = "<msg><location x=\"12.5\" y=\"-45.25\" scale=\"-2\" label=\"Example &amp; address\" poiname=\"Example park\" maptype=\"supplied-map\" poiid=\"example-poi\"/></msg>";

    #[test]
    fn preserves_static_pin_fields() {
        let pin = parse_static_location(PIN).unwrap();
        assert_eq!(pin.latitude, 12.5);
        assert_eq!(pin.longitude, -45.25);
        assert_eq!(pin.scale, Some(-2));
        assert_eq!(pin.map_type.as_deref(), Some("supplied-map"));
        assert_eq!(pin.address.as_deref(), Some("Example & address"));
        let no_address = parse_static_location(&PIN.replace("Example &amp; address", "")).unwrap();
        assert_eq!(no_address.address, None);
        assert_eq!(no_address.name.as_deref(), Some("Example park"));
        let minimal = parse_static_location("<msg><location x='0' y='0'/></msg>").unwrap();
        assert!(minimal.name.is_none() && minimal.map_type.is_none() && minimal.scale.is_none());
    }

    #[test]
    fn rejects_ambiguous_xml_and_invalid_coordinates() {
        for xml in [
            PIN.replace("12.5", "NaN"),
            PIN.replace("12.5", "91"),
            PIN.replace("-45.25", "inf"),
            PIN.replace("-45.25", "-181"),
            PIN.replace("x=\"12.5\"", ""),
            PIN.replace("scale=\"-2\"", "scale=\"1.5\""),
            PIN.replace("<msg>", "<msg xmlns='foreign'>"),
            PIN.replace("<location", "<location xmlns='foreign'"),
            PIN.replace("</msg>", "<location x='1' y='2'/></msg>"),
            PIN.replace("<msg>", "<!DOCTYPE msg><msg>"),
            PIN.replace("/>", "><location/></location>"),
            PIN.replace("Example park", "Example&#10;park"),
            "<sysmsg type='trackmsg'><trackmsg/></sysmsg>".into(),
            "<msg><appmsg><type>17</type><title>Location sharing</title></appmsg></msg>".into(),
        ] {
            assert!(
                parse_static_location(&xml).is_none(),
                "accepted malformed location"
            );
        }
    }
}
