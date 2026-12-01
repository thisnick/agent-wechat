CREATE TABLE IF NOT EXISTS transferTable(transfer_id TEXT PRIMARY KEY, transcation_id TEXT, message_server_id INTEGER, second_message_server_id INTEGER, session_name TEXT, pay_sub_type INTEGER, pay_receiver TEXT, pay_payer TEXT, begin_transfer_time INTEGER, last_modified_time INTEGER, invalid_time INTEGER, last_update_time INTEGER, delay_confirm_flag INTEGER, bubble_clicked_flag INTEGER);
CREATE INDEX IF NOT EXISTS transferTable_MESSAGESERVERID ON transferTable(message_server_id);
CREATE INDEX IF NOT EXISTS transferTable_SECONDMESSAGESERVERID ON transferTable(second_message_server_id);
CREATE INDEX IF NOT EXISTS transferTable_SESSIONNAME ON transferTable(session_name);
CREATE TABLE IF NOT EXISTS redEnvelopeTable(message_server_id INTEGER PRIMARY KEY, session_name TEXT, sender_user_name TEXT, native_url TEXT, send_id TEXT, scene_id INTEGER, hb_status INTEGER, hb_type INTEGER, receive_status INTEGER);
CREATE INDEX IF NOT EXISTS redEnvelopeTable_SENDID ON redEnvelopeTable(send_id);
