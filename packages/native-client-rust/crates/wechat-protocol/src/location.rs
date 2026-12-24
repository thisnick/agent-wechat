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

/// Map scale written into a pin, the zoom level a recipient's map opens at.
const SENT_SCALE: &str = "16";
/// Longest name or address sent, the reader's limit.
const MAX_SENT_TEXT_BYTES: usize = 4096;

/// Build the type-48 message XML of a static pin for
/// [`crate::forward::location_send_request`]. Coordinates are written with six
/// decimals, in the coordinate system the caller gives them in. Without an
/// address the place name is used as the address line too.
pub fn static_location_xml(
    latitude: f64,
    longitude: f64,
    name: &str,
    address: Option<&str>,
) -> anyhow::Result<String> {
    let name = name.trim();
    let address = address.map(str::trim).filter(|s| !s.is_empty());
    let label = address.unwrap_or(name);
    // The writer drops characters XML can't hold and rounds the coordinates, so check them first.
    let line = |text: &str| {
        !text.is_empty()
            && text.len() <= MAX_SENT_TEXT_BYTES
            && !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
    };
    anyhow::ensure!(
        (-90.0..=90.0).contains(&latitude)
            && (-180.0..=180.0).contains(&longitude)
            && line(name)
            && line(label),
        "Invalid static location"
    );
    let mut writer = crate::xml::XmlWriter::with_capacity(256);
    let (x, y) = (format!("{latitude:.6}"), format!("{longitude:.6}"));
    writer.element("msg", &[], |writer| {
        writer.empty_element(
            "location",
            &[
                ("x", &x),
                ("y", &y),
                ("scale", SENT_SCALE),
                ("label", label),
                ("poiname", name),
                ("maptype", "0"),
            ],
        );
    });
    let xml = writer.into_string();
    let read = parse_static_location(&xml);
    anyhow::ensure!(
        read.is_some_and(|pin| {
            pin.name.as_deref() == Some(name) && pin.address.as_deref() == Some(label)
        }),
        "Invalid static location"
    );
    Ok(xml)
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
    fn builds_the_pin_xml_a_recipient_reads() {
        // Written by hand from the attribute set of pins phones send, not from our writer.
        let expected = "<msg><location x=\"37.774900\" y=\"-122.419400\" scale=\"16\" \
            label=\"1 &lt;Main&gt; St &amp; 2nd\" poiname=\"Caf\u{e9} &quot;A&quot;\" maptype=\"0\"/></msg>";
        let xml = static_location_xml(
            37.7749,
            -122.4194,
            " Caf\u{e9} \"A\" ",
            Some("1 <Main> St & 2nd"),
        )
        .unwrap();
        assert_eq!(xml, expected);
        let unnamed_address = static_location_xml(0.0, 180.0, "Park", Some("  ")).unwrap();
        let pin = parse_static_location(&unnamed_address).unwrap();
        assert_eq!(pin.address.as_deref(), Some("Park"));
        assert_eq!((pin.latitude, pin.longitude), (0.0, 180.0));
        for (latitude, longitude, name) in [
            (90.1, 0.0, "Park"),
            (0.0, -180.1, "Park"),
            (f64::NAN, 0.0, "Park"),
            (0.0, f64::INFINITY, "Park"),
            (90.000_000_4, 0.0, "Park"),
            (0.0, -180.000_000_4, "Park"),
            (0.0, 0.0, "  "),
            (0.0, 0.0, "a\nb"),
            (0.0, 0.0, "a\u{1}b"),
        ] {
            assert!(static_location_xml(latitude, longitude, name, None).is_err());
        }
        let long = "a".repeat(4097);
        assert!(static_location_xml(0.0, 0.0, &long, None).is_err());
        let dropped = format!("{}\u{1}", "a".repeat(4096));
        for address in ["1\u{1}Main", "\u{1}", "a\nb", "a\u{ffff}", &long, &dropped] {
            assert!(static_location_xml(0.0, 0.0, "Park", Some(address)).is_err());
        }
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
