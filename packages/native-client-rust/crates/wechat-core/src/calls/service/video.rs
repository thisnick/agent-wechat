use super::*;

impl CallService {
    fn to_codec(codec: CallVideoCodec) -> wechat_calls::video_codec::VideoCodec {
        match codec {
            CallVideoCodec::H265 => wechat_calls::video_codec::VideoCodec::H265,
            CallVideoCodec::H264 => wechat_calls::video_codec::VideoCodec::H264,
            CallVideoCodec::Jpeg => wechat_calls::video_codec::VideoCodec::Jpeg,
        }
    }
    fn from_codec(codec: wechat_calls::video_codec::VideoCodec) -> CallVideoCodec {
        match codec {
            wechat_calls::video_codec::VideoCodec::H265 => CallVideoCodec::H265,
            wechat_calls::video_codec::VideoCodec::H264 => CallVideoCodec::H264,
            wechat_calls::video_codec::VideoCodec::Jpeg => CallVideoCodec::Jpeg,
        }
    }
    pub(super) fn host_video_capabilities(
        &self,
        capabilities: CallCapabilities,
    ) -> Option<CallVideoCapabilities> {
        if !capabilities.direct_video && !capabilities.conference_video {
            return None;
        }
        let host = wechat_calls::video_codec::probe_video_capabilities();
        let hd = self.hd_video_send && capabilities.direct_video;
        Some(CallVideoCapabilities {
            send_codecs: host
                .supported_send_codecs()
                .into_iter()
                .map(Self::from_codec)
                .collect(),
            receive_codecs: host
                .supported_receive_codecs()
                .into_iter()
                .map(Self::from_codec)
                .collect(),
            max_width: Some(if hd { 1920 } else { 640 }),
            max_height: Some(if hd { 1080 } else { 480 }),
            max_fps: Some(15),
        })
    }
    pub(super) fn validate_video_capabilities(video: &CallVideoCapabilities) -> Result<()> {
        if video.send_codecs.len() > 8 || video.receive_codecs.len() > 8 {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        for list in [&video.send_codecs, &video.receive_codecs] {
            for (index, codec) in list.iter().enumerate() {
                if list[..index].contains(codec) {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
            }
        }
        if video.max_width.is_some_and(|w| !(64..=1920).contains(&w))
            || video.max_height.is_some_and(|h| !(64..=1080).contains(&h))
            || video.max_fps.is_some_and(|fps| !(1..=60).contains(&fps))
        {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        Ok(())
    }
    pub(super) fn negotiate_video_formats(
        &self,
        wire: CallVideoCodec,
        video: Option<&CallVideoCapabilities>,
        peer: &str,
    ) -> (Option<CallVideoFormat>, Option<CallVideoFormat>) {
        let hd = self.hd_video_send && !peer.ends_with("@chatroom");
        (
            Self::negotiate_video_format(wire, video, true, hd),
            Self::negotiate_video_format(wire, video, false, false),
        )
    }
    fn negotiate_video_format(
        wire: CallVideoCodec,
        client_video: Option<&CallVideoCapabilities>,
        is_send: bool,
        hd: bool,
    ) -> Option<CallVideoFormat> {
        let video = client_video?;
        let codecs = if is_send {
            &video.send_codecs
        } else {
            &video.receive_codecs
        };
        if codecs.is_empty() {
            return None;
        }
        let host = wechat_calls::video_codec::probe_video_capabilities();
        let wanted: Vec<_> = codecs.iter().copied().map(Self::to_codec).collect();
        let (selected, passthrough) = wechat_calls::video_codec::negotiate_video_codec(
            Self::to_codec(wire),
            &wanted,
            &host,
            is_send,
        )?;
        let codec = Self::from_codec(selected);
        // Both dimensions are required to opt in. Partial requests retain the SD ceilings.
        let hd = hd && is_send && video.max_width.is_some() && video.max_height.is_some();
        let max_width = video
            .max_width
            .unwrap_or(640)
            .clamp(64, if hd { 1920 } else { 640 });
        let max_height = video
            .max_height
            .unwrap_or(480)
            .clamp(64, if hd { 1080 } else { 480 });
        let max_fps = video.max_fps.unwrap_or(15).clamp(1, 15);
        Some(CallVideoFormat {
            codec,
            mode: if passthrough {
                CallVideoMode::Passthrough
            } else {
                CallVideoMode::Transcoded
            },
            max_width,
            max_height,
            max_fps,
            bitrate_kbps: (!passthrough && codec != CallVideoCodec::Jpeg)
                .then(|| video_send_kbps(max_width, max_height)),
        })
    }
}
