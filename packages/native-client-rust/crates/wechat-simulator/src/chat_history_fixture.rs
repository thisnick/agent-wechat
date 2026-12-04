//! A synthetic Combine and Forward chat history (appmsg `49/19`) for scenes and journeys.
//!
//! The XML follows the shape official clients send: `<recorditem>` holds an escaped
//! `<recordinfo>`, each forwarded message is a `<dataitem datatype=…>`, and a nested history
//! sits in its item's `<recordxml>`. The image, file and video items carry CDN references to
//! objects the simulator serves, each with its own file ID and 32-hex key, as real record items
//! do. Thumbnails have file IDs of their own and no `thumbfiletype`, so they are fetched with
//! file type 1.
use super::*;

/// Forwarded messages' senders, as the history saves their display names.
const DANIEL: &str = "Daniel Park";
const MEI: &str = "Mei Chen";
const LIN: &str = "Lin Wei";

/// One item's CDN object as its `<dataitem>` names it.
struct Object {
    url: String,
    key: String,
    size: usize,
}

/// The CDN objects of the history's image, video and file items.
struct Objects {
    photo: (Object, Object),
    video: (Object, Object),
    file: Object,
}

/// Stores the items' objects for download, each under its own file ID and key.
fn objects(tx: &Connection, account: &str, peer: &str) -> Result<Objects> {
    let head = head(tx, account)?;
    let object = |label: &str, bytes: &[u8], quality: MediaQuality, name: &str| {
        let material = Sha256::digest(format!("{account}:chat_history:{head}:{label}"));
        let file_key = hex(&material[..16]);
        let prepared =
            PreparedUpload::with_material(bytes, quality, name, peer, &material[16..], &file_key)?;
        let stored = fixture_object(tx, account, &prepared, quality, bytes)?;
        anyhow::Ok(Object {
            url: stored.descriptor.file_id.clone(),
            key: hex(&material[16..]),
            size: bytes.len(),
        })
    };
    let photo = landscape(320, 200, image::ImageFormat::Png)?;
    let thumb = landscape(160, 100, image::ImageFormat::Jpeg)?;
    let video: &[u8] = include_bytes!("../fixtures/sample.mp4");
    let file: &[u8] = b"Saturday\n08:00 Leave from the station\n10:30 Lake trail\n13:00 Lunch\n";
    Ok(Objects {
        photo: (
            object("photo", &photo, MediaQuality::Original, "lake.png")?,
            object("photo-thumb", &thumb, MediaQuality::Original, "lake.jpg")?,
        ),
        video: (
            object("video", video, MediaQuality::Video, "trail.mp4")?,
            object("video-thumb", &thumb, MediaQuality::Original, "trail.jpg")?,
        ),
        file: object("file", file, MediaQuality::File, "trip-itinerary.txt")?,
    })
}

/// The `<msg>` XML of a forwarded history, after storing its items' objects for download.
/// `sender` is who forwarded the history: the contact, or the member who sent it in a group.
pub(super) fn message_xml(
    tx: &Connection,
    account: &str,
    peer: &str,
    sender: &str,
) -> Result<String> {
    let now = i64::from(clock(tx)?);
    let Objects { photo, video, file } = objects(tx, account, peer)?;
    let nested = record(
        &format!("Chat History of {MEI} and {LIN}"),
        &[
            item(1, LIN, now - 7_200, "<datadesc>Is the lake trail open this weekend?</datadesc>"),
            item(1, MEI, now - 7_140, "<datadesc>Yes, they reopened it last month</datadesc>"),
            item(
                5,
                MEI,
                now - 7_080,
                "<datatitle>Lake trail conditions</datatitle><datadesc>Trail map and opening hours</datadesc>\
                 <link>https://example.com/lake-trail</link>",
            ),
        ],
    );
    let items = [
        item(1, DANIEL, now - 3_600, "<datadesc>Here is everything for Saturday</datadesc>"),
        item(2, DANIEL, now - 3_540, &media("png", &photo.0, Some(&photo.1))),
        item(
            8,
            MEI,
            now - 3_480,
            &format!(
                "<datatitle>trip-itinerary.txt</datatitle>{}",
                media("txt", &file, None)
            ),
        ),
        item(
            4,
            MEI,
            now - 3_420,
            &format!("<duration>1</duration>{}", media("mp4", &video.0, Some(&video.1))),
        ),
        item(
            17,
            DANIEL,
            now - 3_360,
            &format!(
                "<datatitle>Chat History of {MEI} and {LIN}</datatitle>\
                 <datadesc>{LIN}: Is the lake trail open this weekend?\n{MEI}: Yes, they reopened it last month</datadesc>\
                 <recordxml>{nested}</recordxml>"
            ),
        ),
        item(1, MEI, now - 3_300, "<datadesc>See you at the station!</datadesc>"),
    ];
    let title = format!("Chat History of {DANIEL} and {MEI}");
    let description = format!(
        "{DANIEL}: Here is everything for Saturday\n{DANIEL}: [Image]\n{MEI}: [File] trip-itinerary.txt\n{MEI}: [Video]"
    );
    Ok(format!(
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title>{}</title><des>{}</des><action>view</action>\
         <type>19</type><showtype>0</showtype><url>https://support.weixin.qq.com/cgi-bin/mmsupport-bin/readtemplate?t=page/favorite_record__w_unsupport</url>\
         <recorditem>{}</recorditem><appattach><cdnthumbaeskey/><aeskey/></appattach></appmsg>\
         <fromusername>{sender}</fromusername><scene>0</scene><appinfo><version>1</version><appname/></appinfo></msg>",
        escape(&title),
        escape(&description),
        escape(&record(&title, &items)),
    ))
}

/// A `<recordinfo>` holding `items`, which are already XML.
fn record(title: &str, items: &[String]) -> String {
    format!(
        "<recordinfo><title>{}</title><desc/><datalist count=\"{}\">{}</datalist><favusername/></recordinfo>",
        escape(title),
        items.len(),
        items.concat()
    )
}

/// One `<dataitem>`: the sender and send time every item has, then `fields`.
fn item(data_type: u32, sender: &str, sent: i64, fields: &str) -> String {
    let id = hex(&Sha256::digest(format!("{sender}:{sent}:{fields}"))[..16]);
    format!(
        "<dataitem datatype=\"{data_type}\" dataid=\"{id}\">{fields}<sourcename>{}</sourcename>\
         <sourcetime>{}</sourcetime><srcMsgCreateTime>{sent}</srcMsgCreateTime></dataitem>",
        escape(sender),
        source_time(sent)
    )
}

/// The CDN fields of an item's full copy and, for an image or video, its thumbnail.
fn media(format: &str, data: &Object, thumb: Option<&Object>) -> String {
    let mut out = format!(
        "<datafmt>{format}</datafmt><cdndataurl>{}</cdndataurl><cdndatakey>{}</cdndatakey>\
         <datasize>{}</datasize>",
        data.url, data.key, data.size
    );
    if let Some(thumb) = thumb {
        out += &format!(
            "<cdnthumburl>{}</cdnthumburl><cdnthumbkey>{}</cdnthumbkey><thumbsize>{}</thumbsize>",
            thumb.url, thumb.key, thumb.size
        );
    }
    out
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `sourcetime` as clients write it, `YYYY-MM-DD HH:MM`, here in UTC.
fn source_time(unix: i64) -> String {
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let (days, seconds) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3_600,
        seconds % 3_600 / 60
    )
}

/// A lake-and-sky picture, so the history's photo is told apart from other fixtures.
fn landscape(width: u32, height: u32, format: image::ImageFormat) -> Result<Vec<u8>> {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        let horizon = height * 3 / 5;
        if y < horizon {
            image::Rgb([
                (120 + y * 60 / height) as u8,
                (180 + y * 40 / height) as u8,
                235,
            ])
        } else {
            image::Rgb([
                30,
                (110 + x * 40 / width) as u8,
                (150 + y * 30 / height) as u8,
            ])
        }
    });
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_time_formats_utc_dates() {
        assert_eq!(source_time(1_700_000_000), "2023-11-14 22:13");
        assert_eq!(source_time(951_782_400), "2000-02-29 00:00");
        assert_eq!(source_time(0), "1970-01-01 00:00");
    }
}
