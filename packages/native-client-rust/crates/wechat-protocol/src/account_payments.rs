//! Account-owned WeChat Pay transfer (CGI 385 `tenpay`) and red packet
//! (CGIs 1581, 1685, 1585 `mmpay-bin`) requests.
use super::*;
use crate::payments::{TransferAction, TransferActionReply, TransferQuery, TransferRef};
use crate::red_packets::{
    RedPacketDetailReply, RedPacketDetailRequest, RedPacketOpenReply, RedPacketOpenRequest,
    RedPacketReceiveReply, RedPacketRef,
};

impl NativeClient {
    /// Ask the service for a received transfer's status (command 84). It moves
    /// no money and may be repeated.
    pub async fn query_transfer(&self, transfer: &TransferRef) -> Result<TransferQuery> {
        let transfer = transfer.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::payments::CGI,
                    Cow::Borrowed(crate::payments::PATH),
                    crate::payments::query_request(state, &transfer)?,
                ))
            },
            |_, raw| crate::payments::decode_query_response(&raw),
        )
        .await
    }

    /// Accept or refuse a received transfer (command 85). This moves money and
    /// carries no request ID, so the service can't recognize a repeat: after
    /// any error the outcome is uncertain. Never send it again; query the
    /// transfer instead.
    pub async fn act_on_transfer(
        &self,
        transfer: &TransferRef,
        action: TransferAction,
    ) -> Result<TransferActionReply> {
        let transfer = transfer.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::payments::CGI,
                    Cow::Borrowed(crate::payments::PATH),
                    crate::payments::action_request(state, &transfer, action)?,
                ))
            },
            |_, raw| crate::payments::decode_action_response(&raw),
        )
        .await
    }

    /// Inspect a red packet's cover status (`receivewxhb`, CGI 1581). It moves
    /// no money and returns the `timingIdentifier` needed to open it.
    pub async fn receive_red_packet(
        &self,
        red_packet: &RedPacketRef,
    ) -> Result<RedPacketReceiveReply> {
        let red_packet = red_packet.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::red_packets::RECEIVE_CGI,
                    Cow::Borrowed(crate::red_packets::RECEIVE_PATH),
                    crate::red_packets::receive_request(state, &red_packet)?,
                ))
            },
            |_, raw| crate::red_packets::decode_receive_response(&raw),
        )
        .await
    }

    /// Open a red packet (`openwxhb`, CGI 1685). This claims money and carries
    /// no client request ID: after any error the outcome is uncertain. Never
    /// resend automatically; call [`Self::receive_red_packet`] instead.
    pub async fn open_red_packet(
        &self,
        request: &RedPacketOpenRequest,
    ) -> Result<RedPacketOpenReply> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::red_packets::OPEN_CGI,
                    Cow::Borrowed(crate::red_packets::OPEN_PATH),
                    crate::red_packets::open_request(state, &request)?,
                ))
            },
            |_, raw| crate::red_packets::decode_open_response(&raw),
        )
        .await
    }

    /// Query a red packet's receipt totals and claim records (`qrydetailwxhb`,
    /// CGI 1585). It moves no money and may be repeated.
    pub async fn query_red_packet_detail(
        &self,
        request: &RedPacketDetailRequest,
    ) -> Result<RedPacketDetailReply> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::red_packets::DETAIL_CGI,
                    Cow::Borrowed(crate::red_packets::DETAIL_PATH),
                    crate::red_packets::detail_request(state, &request)?,
                ))
            },
            |_, raw| crate::red_packets::decode_detail_response(&raw),
        )
        .await
    }
}
