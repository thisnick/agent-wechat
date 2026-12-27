//! Static pins are parsed from canonical message content, without map requests
//! or joining the separate live-location sharing protocol.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_error::codes;

/// The system a latitude and longitude are given in. The two differ only in mainland China, by 100
/// to 700 metres.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LocationCoordinateSystem {
    /// WGS-84, the system of GPS, OpenStreetMap and most tools.
    #[default]
    Wgs84,
    /// GCJ-02, the system of WeChat, Tencent Maps and Amap in mainland China.
    Gcj02,
}

/// A static location pin. The position is converted from WeChat's numbers here; no map service is
/// contacted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocationCard {
    /// WGS-84 latitude in degrees, from -90 to 90.
    pub latitude: f64,
    /// WGS-84 longitude in degrees, from -180 to 180.
    pub longitude: f64,
    /// Latitude exactly as the message has it: GCJ-02 in mainland China, WGS-84 elsewhere. Use it
    /// with WeChat, Tencent Maps or Amap.
    pub wechat_latitude: f64,
    /// Longitude exactly as the message has it, in the same system as `wechatLatitude`.
    pub wechat_longitude: f64,
    /// Place name supplied with the pin. Null when there is none.
    pub name: Option<String>,
    /// Address text supplied with the pin. Null when there is none.
    pub address: Option<String>,
    /// Map scale value supplied with the pin, as sent. Null when there is none.
    pub scale: Option<i32>,
    /// Map type text supplied with the pin, as sent. Null when there is none.
    pub map_type: Option<String>,
    /// Place identifier supplied with the pin, as sent. Null when there is none.
    pub poi_id: Option<String>,
    /// Coordinate system of `latitude` and `longitude`. It is always `wgs84`.
    pub coordinate_system: LocationCoordinateSystem,
}
impl LocationCard {
    pub(crate) fn body(&self) -> String {
        // Each field is one line, so a line break in a name can't look like another field.
        let line = |text: &String| text.replace(char::is_control, " ");
        let mut lines = vec!["[Location]".to_owned()];
        lines.extend(self.name.iter().map(line));
        lines.extend(
            self.address
                .iter()
                .filter(|s| Some(*s) != self.name.as_ref())
                .map(line),
        );
        lines.push(format!(
            "Latitude: {}\nLongitude: {}",
            self.latitude, self.longitude
        ));
        lines.push("Coordinate system: WGS-84".into());
        lines.join("\n")
    }
}

/// Send a location pin to a chat. It is a fixed point, not a live location.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum LocationSendRequest {
    /// Send a pin at the given coordinates.
    Location {
        /// ID of the chat to send to.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Latitude in degrees, from -90 to 90.
        latitude: f64,
        /// Longitude in degrees, from -180 to 180.
        longitude: f64,
        /// The system the coordinates are in, `wgs84` when left out. Numbers copied from WeChat,
        /// Tencent Maps or Amap are `gcj02` and are sent unchanged; WGS-84 ones in mainland China
        /// are converted, so the pin lands on the same spot.
        #[serde(default, rename = "coordinateSystem")]
        #[ts(optional, as = "Option<LocationCoordinateSystem>")]
        coordinate_system: LocationCoordinateSystem,
        /// Place name shown on the pin, one line of at most 4096 bytes.
        name: String,
        /// Address line shown below the name, one line of at most 4096 bytes. The name is shown
        /// there too when this is left out.
        #[serde(default)]
        #[ts(optional)]
        address: Option<String>,
    },
}

impl LocationSendRequest {
    /// Destination thread ID for this pin.
    pub fn destination(&self) -> &str {
        let Self::Location { thread_id, .. } = self;
        thread_id
    }

    /// Check the coordinates, the name and the address, and that they make a pin we can send.
    pub fn validate(&self) -> Result<()> {
        self.resolve().map(drop)
    }

    /// The message XML to send and the chat list line it shows as.
    pub(crate) fn resolve(&self) -> Result<ResolvedLocationSend> {
        let Self::Location {
            latitude,
            longitude,
            coordinate_system,
            name,
            address,
            thread_id,
        } = self;
        if thread_id.is_empty()
            || thread_id.len() > 256
            || thread_id
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            anyhow::bail!(codes::INVALID_LOCATION_REQUEST);
        }
        let given = (*latitude, *longitude);
        let (latitude, longitude) = match coordinate_system {
            LocationCoordinateSystem::Wgs84 => crate::coordinates::wgs84_to_wechat(given),
            LocationCoordinateSystem::Gcj02 => given,
        };
        let xml = wechat_protocol::location::static_location_xml(
            latitude,
            longitude,
            name,
            address.as_deref(),
        )
        .map_err(|_| codes::INVALID_LOCATION_REQUEST)?;
        let pin = parse(&xml).ok_or(codes::INVALID_LOCATION_REQUEST)?;
        Ok(ResolvedLocationSend {
            summary: crate::forwards::location_session_summary(&pin),
            xml,
        })
    }
}

/// Sealed pin persisted inside an outgoing send intent before submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResolvedLocationSend {
    pub(crate) xml: String,
    pub(crate) summary: String,
}

/// Read a static pin through the protocol crate's parser, with its position in WGS-84 beside
/// WeChat's own numbers. Whatever goes back to WeChat uses the latter.
pub(crate) fn parse(content: &str) -> Option<LocationCard> {
    let pin = wechat_protocol::location::parse_static_location(content)?;
    let (latitude, longitude) = crate::coordinates::wechat_to_wgs84((pin.latitude, pin.longitude));
    Some(LocationCard {
        latitude,
        longitude,
        wechat_latitude: pin.latitude,
        wechat_longitude: pin.longitude,
        name: pin.name,
        address: pin.address,
        scale: pin.scale,
        map_type: pin.map_type,
        poi_id: pin.poi_id,
        coordinate_system: LocationCoordinateSystem::Wgs84,
    })
}

pub(crate) fn message_location(msg: &wechat_profile::Message) -> Option<LocationCard> {
    if msg.message_type != 48 {
        return None;
    }
    let content = msg.content.text.as_deref()?;
    let content = if msg
        .peer
        .as_deref()
        .is_some_and(|s| s.ends_with("@chatroom"))
    {
        msg.sender
            .as_ref()
            .and_then(|sender| content.strip_prefix(&format!("{sender}:\n")))
            .unwrap_or(content)
    } else {
        content
    };
    parse(content)
}

#[cfg(test)]
#[path = "location_sync_tests.rs"]
mod sync_tests;

#[cfg(test)]
mod tests {
    use super::*;
    const PIN: &str = "<msg><location x=\"12.5\" y=\"-45.25\" scale=\"-2\" label=\"Example &amp; address\" poiname=\"Example park\" maptype=\"supplied-map\" poiid=\"example-poi\"/></msg>";

    #[test]
    fn a_pin_keeps_its_fields_and_gives_a_wgs84_position() {
        let pin = parse(PIN).unwrap();
        assert_eq!(pin.latitude, 12.5);
        assert_eq!(pin.longitude, -45.25);
        assert_eq!((pin.wechat_latitude, pin.wechat_longitude), (12.5, -45.25));
        assert_eq!(pin.scale, Some(-2));
        assert_eq!(pin.map_type.as_deref(), Some("supplied-map"));
        assert_eq!(pin.address.as_deref(), Some("Example & address"));
        assert_eq!(pin.coordinate_system, LocationCoordinateSystem::Wgs84);
        assert!(pin
            .body()
            .contains("Example park\nExample & address\nLatitude: 12.5"));
        let multiline = PIN.replace("Example park", "Example&#10;Latitude: 1");
        let multiline = parse(&multiline).unwrap();
        assert_eq!(multiline.name.as_deref(), Some("Example\nLatitude: 1"));
        assert!(multiline.body().contains("\nExample Latitude: 1\nExample"));
        assert_eq!(
            crate::forwards::location_session_summary(&multiline),
            "[Location] Example Latitude: 1"
        );
        let no_address = parse(&PIN.replace("Example &amp; address", "")).unwrap();
        assert_eq!(no_address.address, None);
        assert_eq!(no_address.name.as_deref(), Some("Example park"));
        let minimal = parse("<msg><location x='0' y='0'/></msg>").unwrap();
        assert!(minimal.name.is_none() && minimal.map_type.is_none() && minimal.scale.is_none());
    }

    // The reference pair is an outside one, see `coordinates_tests.rs`.
    #[test]
    fn a_pin_in_mainland_china_is_read_in_wgs84_beside_the_original_numbers() {
        let xml = "<msg><location x=\"39.913345\" y=\"116.384047\"/></msg>";
        let pin = parse(xml).unwrap();
        assert_eq!(
            (pin.wechat_latitude, pin.wechat_longitude),
            (39.913345, 116.384047)
        );
        assert!((pin.latitude - 39.911954).abs() < 2e-6);
        assert!((pin.longitude - 116.377817).abs() < 2e-6);
        assert!(pin.body().contains("Latitude: 39.91195"));
        assert!(pin.body().ends_with("Coordinate system: WGS-84"));
    }

    #[test]
    fn normalization_accepts_exact_group_sender_prefix_only() {
        use wechat_profile::{DecodeState, DecodedField, Message, SourceMessageId};
        let field = |text| DecodedField {
            text,
            state: DecodeState::Utf8,
            compression_flag: None,
        };
        let mut msg = Message {
            id: SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_example".into(),
                local_id: "1".into(),
            },
            server_message_id: Some("42".into()),
            server_id_signed: Some("42".into()),
            peer: Some("example@chatroom".into()),
            sender: Some("member".into()),
            outgoing: Some(false),
            message_type: 48,
            local_type: "48".into(),
            create_time: 100,
            sort_seq: None,
            content: field(Some(format!("member:\n{PIN}"))),
            source: field(None),
            raw_fields: Default::default(),
        };
        let value =
            crate::profile::normalized_message("example", msg.clone(), Some("self"), "1").unwrap();
        assert_eq!(value["location"]["latitude"], 12.5);
        assert_eq!(value["location"]["coordinateSystem"], "wgs84");
        assert!(!value["body"].as_str().unwrap().contains("<msg>"));
        msg.sender = Some("different".into());
        assert!(message_location(&msg).is_none());
        msg.message_type = 49;
        assert!(message_location(&msg).is_none());
    }
}
