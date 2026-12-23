//! Account-owned POI search and live TrackRoom location-sharing RPCs.
use super::*;
use crate::location as loc;

impl NativeClient {
    /// Search nearby points of interest (`getpoilist`, CGI 457).
    pub async fn get_poi_list(
        &self,
        latitude: f64,
        longitude: f64,
        keyword: &str,
        scene: u32,
    ) -> Result<loc::PoiListResult> {
        let kw = keyword.trim().to_owned();
        let op_code = if kw.is_empty() { 0 } else { 1 };
        self.account_single_rpc(
            move |state| {
                Ok((
                    loc::GET_POI_LIST_CGI,
                    Cow::Borrowed(loc::GET_POI_LIST_PATH),
                    loc::encode_get_poi_list(state, latitude, longitude, &kw, scene, op_code)?,
                ))
            },
            |_, raw| loc::decode_get_poi_list(&raw),
        )
        .await
    }

    /// Join or open a live location-sharing room (`jointrackroom`, CGI 490).
    pub async fn enter_track_room(&self, chat_name: &str, scene: u32) -> Result<String> {
        let chat_name = chat_name.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    loc::ENTER_TRACK_ROOM_CGI,
                    Cow::Borrowed(loc::ENTER_TRACK_ROOM_PATH),
                    loc::encode_enter_track_room(state, &chat_name, scene)?,
                ))
            },
            |_, raw| loc::decode_enter_track_room(&raw),
        )
        .await
    }

    /// Push a position update and read participants (`refreshtrackroom`, CGI 492).
    pub async fn refresh_track_room(
        &self,
        req: &loc::RefreshTrackRoomRequest,
    ) -> Result<loc::TrackRoomState> {
        let req = req.clone();
        let room_id = req.track_room_id.trim().to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    loc::REFRESH_TRACK_ROOM_CGI,
                    Cow::Borrowed(loc::REFRESH_TRACK_ROOM_PATH),
                    loc::encode_refresh_track_room(state, &req)?,
                ))
            },
            move |_, raw| loc::decode_refresh_track_room(&raw, &room_id),
        )
        .await
    }

    /// Leave a live location-sharing room (`exittrackroom`, CGI 491).
    pub async fn exit_track_room(&self, track_room_id: &str, scene: u32) -> Result<bool> {
        let room_id = track_room_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    loc::EXIT_TRACK_ROOM_CGI,
                    Cow::Borrowed(loc::EXIT_TRACK_ROOM_PATH),
                    loc::encode_exit_track_room(state, &room_id, scene)?,
                ))
            },
            |_, raw| loc::decode_exit_track_room(&raw),
        )
        .await
    }
}
