//! Image uploads against a scripted CDN. The expected request fields of an upload without an
//! original (`filetype` 2, the thumbnail on the first request, no `midimg*` fields, format 0 for
//! JPEG and PNG) are written by hand from the static analysis of the official Linux 4.1.13.26 and
//! Android 8.0.80 uploaders, not produced by this crate's encoder. The images, replies and file
//! IDs are synthetic.
use super::*;
use crate::media::tests::{block_on, client, PostHttp, RecordingClock};

/// Pixels a PNG or JPEG cannot shrink much, so copies span several upload ranges.
fn noise_rgb(width: u32, height: u32) -> image::RgbImage {
    let mut seed = 11u32;
    image::RgbImage::from_fn(width, height, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let [r, g, b, _] = seed.to_le_bytes();
        image::Rgb([r, g, b])
    })
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(noise_rgb(width, height))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let rgb = image::RgbImage::from_pixel(width, height, image::Rgb([12, 40, 80]));
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new(&mut out)
        .encode_image(&rgb)
        .unwrap();
    out
}

/// Answer each request as the CDN does, echoing its range and giving one file ID.
fn reply(fields: &CdnFields) -> CdnFields {
    let mut reply = CdnFields::new();
    put(&mut reply, "retcode", 0);
    for key in ["seq", "rangestart", "rangeend"] {
        reply.insert(key.into(), fields[key].clone());
    }
    reply.insert("fileid".into(), b"image-object".to_vec());
    reply
}

#[test]
fn an_image_without_an_original_uploads_its_standard_copy_as_filetype_2() {
    let standard = png(300, 200);
    assert!(standard.len() > 2 * UPLOAD_CHUNK);
    let thumbnail = jpeg(180, 120);
    let p = PreparedStandardImageUpload::prepare(&standard, &thumbnail, "photo.png", "filehelper")
        .unwrap();
    assert_eq!((p.width, p.height), (300, 200));
    let total = p.standard.encrypted.len();
    let mut requests = 0;
    let post = |path: &str, fields: &CdnFields| -> Result<CdnFields> {
        assert_eq!(path, "/uploadv3");
        assert_eq!(integer(fields, "filetype")?, 2);
        assert_eq!(integer(fields, "totalsize")?, total as i64);
        assert_eq!(integer(fields, "rawtotalsize")?, standard.len() as i64);
        assert_eq!(fields["filemd5"], hex::encode(md5(&standard)).into_bytes());
        pack_cdn(fields)?;
        let start = integer(fields, "rangestart")? as usize;
        let end = integer(fields, "rangeend")? as usize;
        assert_eq!(fields["filedata"], p.standard.encrypted[start..=end]);
        let first = start == 0;
        assert_eq!(integer(fields, "hasthumb")?, i64::from(first));
        assert_eq!(fields.contains_key("thumbdata"), first);
        for key in [
            "midimgdata",
            "midimgmd5",
            "midimgrawsize",
            "midimgtotalsize",
            "midimgchecksum",
            "imgwidth",
            "imgheight",
        ] {
            assert!(!fields.contains_key(key), "{key}");
        }
        if first {
            assert_eq!(fields["thumbdata"], p.thumbnail.encrypted);
            assert_eq!(integer(fields, "file_format")?, 0);
            assert_eq!(integer(fields, "mid_format")?, 0);
        }
        requests += 1;
        Ok(reply(fields))
    };
    let uploaded = {
        let (http, clock) = (PostHttp::new(post), RecordingClock::new(1_700_000_000));
        block_on(client().upload_standard_image_async(&p, &http, &clock)).unwrap()
    };
    assert_eq!(requests, total.div_ceil(UPLOAD_CHUNK));
    assert!(uploaded.original.is_none());
    assert_eq!(uploaded.standard.descriptor.quality, MediaQuality::Standard);
    assert_eq!(uploaded.standard.plaintext_bytes as usize, standard.len());
    assert_eq!(uploaded.standard.width, Some(300));
    assert_eq!(
        uploaded.thumbnail.descriptor.quality,
        MediaQuality::Thumbnail
    );
    for copy in [&uploaded.standard, &uploaded.thumbnail] {
        assert_eq!(copy.descriptor.file_id, "image-object");
        assert_eq!(copy.descriptor.aes_key, p.standard.aes_key);
    }
    // The submission then names no original (CGI 110 field 11 is 0).
    let xml = crate::media_send::local_image_xml(&uploaded).unwrap();
    assert!(xml.contains("hdlength=\"0\"") && xml.contains("cdnbigimgurl=\"\""));
}

#[test]
fn png_originals_and_large_standard_copies_upload_with_an_original() {
    let original = png(400, 300);
    let standard = png(200, 150);
    assert!(standard.len() > 65_520);
    let p = PreparedImageUpload::prepare(
        &original,
        &standard,
        &jpeg(180, 135),
        "photo.png",
        "filehelper",
    )
    .unwrap();
    assert_eq!((p.width, p.height), (400, 300));
    assert_eq!((p.standard.width, p.standard.height), (200, 150));
    let post = |_: &str, fields: &CdnFields| -> Result<CdnFields> {
        assert_eq!(integer(fields, "filetype")?, 1);
        if integer(fields, "rangestart")? == 0 {
            assert_eq!(fields["midimgdata"], p.standard.encrypted);
            assert_eq!(integer(fields, "midimgrawsize")?, standard.len() as i64);
        }
        Ok(reply(fields))
    };
    let (http, clock) = (PostHttp::new(post), RecordingClock::new(1_700_000_000));
    let uploaded = block_on(client().upload_image_async(&p, &http, &clock)).unwrap();
    assert_eq!(
        uploaded.original.unwrap().plaintext_bytes as usize,
        original.len()
    );
}

#[test]
fn image_copies_must_be_jpeg_or_png_and_thumbnails_jpeg() {
    let mut gif = std::io::Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(noise_rgb(20, 20))
        .write_to(&mut gif, image::ImageFormat::Gif)
        .unwrap();
    let gif = gif.into_inner();
    let prepare = |standard: &[u8], thumbnail: &[u8]| {
        PreparedStandardImageUpload::prepare(standard, thumbnail, "photo", "filehelper")
    };
    assert!(prepare(&gif, &jpeg(10, 10)).is_err());
    assert!(prepare(&jpeg(40, 30), &png(10, 10)).is_err());
    // A thumbnail larger than its standard copy is refused.
    assert!(prepare(&jpeg(40, 30), &jpeg(60, 45)).is_err());
    assert!(prepare(&jpeg(40, 30), &jpeg(40, 30)).is_ok());
    // An upright thumbnail of a rotated copy has its edges exchanged.
    assert!(prepare(&jpeg(40, 30), &jpeg(30, 40)).is_ok());
}
