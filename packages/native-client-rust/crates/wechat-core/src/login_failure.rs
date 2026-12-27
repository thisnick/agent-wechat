//! What a failed sign-in reports.
use super::*;
use crate::LocalFault;

impl Core {
    /// Starts a sign-in. The same `idempotency_key` returns the same sign-in.
    pub async fn login_keyed(
        self: &Arc<Self>,
        account: &str,
        request: LoginRequest,
        idempotency_key: Option<&str>,
    ) -> Result<Operation> {
        self.start_login(account, request, idempotency_key)
            .await
            .map_err(LocalFault::name)
    }
}

pub(super) fn login_failure_result(error: &anyhow::Error) -> Value {
    let fault = LocalFault::find(error);
    let message = error.to_string();
    let listed = [
        "account_identity_mismatch",
        "account_database_password_mismatch",
        "account_device_mismatch",
        "profile_identity_unavailable",
        "profile_database_password_required",
        "profile_saved_key_info_unavailable",
        "profile_network_routing_unavailable",
        "profile_keys_unavailable",
        "profile_database_unavailable",
        "profile_changed_during_login",
        "profile_resource_limit",
        "profile_cipher_unavailable",
        "profile_io_failed",
        "profile_unavailable",
    ]
    .into_iter()
    .find(|code| message == *code);
    let code = match (fault, listed) {
        // Reaching the open-file limit explains a failed profile read better
        // than the read's own code does.
        (Some(LocalFault::TooManyOpenFiles), _) => codes::TOO_MANY_OPEN_FILES.as_str(),
        (_, Some(code)) => code,
        _ if auth_rejected(error) => "auth_required",
        (Some(fault), None) => fault.code().as_str(),
        (None, None) => "login_failed",
    };
    let mut result = json!({"code":code,"retryable":false});
    // Name the step and code WeChat refused, so a report of a failed sign-in
    // shows which rejection ended it. Codes only; never the response body.
    if let Some(failure) = wechat_protocol::ServiceRejected::find(error) {
        result["service"] = json!(login_service_name(failure.service));
        result["serviceCode"] = json!(failure.code);
    }
    if let Some(
        wechat_profile::ProfileError::KeyMismatch(relative)
        | wechat_profile::ProfileError::KeyUnavailable(relative)
        | wechat_profile::ProfileError::DatabaseOpen(relative),
    ) = error.downcast_ref::<wechat_profile::ProfileError>()
    {
        // Relative profile inventory names are useful for repair. Never include
        // source HOME paths, SQL, parameters or credential material.
        if relative.len() <= 4096
            && std::path::Path::new(relative)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && !relative.contains(['\\', '\0'])
        {
            result["database"] = json!(relative);
        }
    }
    result
}
/// Stable name for the sign-in step that returned a service code.
fn login_service_name(service: wechat_protocol::Service) -> &'static str {
    use wechat_protocol::Service;
    match service {
        Service::Heartbeat => "heartbeat",
        Service::AutomaticAuthentication => "automatic_authentication",
        Service::SavedDeviceLogin => "saved_device_login",
        Service::QrLogin => "qr_login",
        Service::LoginPoll => "login_poll",
        Service::AccountAuthentication => "account_authentication",
        Service::NativeEnvelope => "native_envelope",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::super::identity::password_admission_error;
    use super::*;

    #[test]
    fn login_admission_preserves_the_failure_kind_without_disclosing_credential_material() {
        use wechat_profile::ProfileError;
        for (error, code, database) in [
            (
                ProfileError::KeyMismatch("contact/contact.db".into()),
                "account_database_password_mismatch",
                Some("contact/contact.db"),
            ),
            (
                ProfileError::DatabaseOpen("contact/contact.db".into()),
                "profile_database_unavailable",
                Some("contact/contact.db"),
            ),
            (
                ProfileError::SourceChanged,
                "profile_changed_during_login",
                None,
            ),
            (ProfileError::ResourceLimit, "profile_resource_limit", None),
            (
                ProfileError::SqlcipherUnavailable,
                "profile_cipher_unavailable",
                None,
            ),
            (
                ProfileError::Io(std::io::Error::other("private path and secret parameters")),
                "profile_io_failed",
                None,
            ),
        ] {
            let error = password_admission_error(error);
            let result = login_failure_result(&error);
            assert_eq!(result["code"], code);
            assert_eq!(result["database"].as_str(), database);
            assert_eq!(result["retryable"], false);
            assert!(!result.to_string().contains("secret"));
            assert!(!result.to_string().contains("private path"));
        }
        for relative in ["/private/home/contact.db", "../other.db", "bad\\path.db"] {
            let error = password_admission_error(ProfileError::KeyMismatch(relative.into()));
            assert!(login_failure_result(&error).get("database").is_none());
        }
    }

    #[test]
    fn login_failures_report_the_refusing_step_and_code() {
        use wechat_protocol::{Service, ServiceRejected};
        // A saved-login refusal that does not permit QR fallback still names
        // its step and code, so a failed sign-in report shows the cause.
        let error = anyhow::Error::new(ServiceRejected::new(Service::SavedDeviceLogin, -100))
            .context("saved login failed");
        let result = login_failure_result(&error);
        assert_eq!(result["code"], "login_failed");
        assert_eq!(result["service"], "saved_device_login");
        assert_eq!(result["serviceCode"], -100);
        assert_eq!(result["retryable"], false);
        let error = anyhow::Error::new(ServiceRejected::new(
            Service::Heartbeat,
            ServiceRejected::SESSION_REJECTED,
        ));
        let result = login_failure_result(&error);
        assert_eq!(result["code"], "auth_required");
        assert_eq!(result["service"], "heartbeat");
        assert_eq!(result["serviceCode"], -13);
        let error = anyhow::Error::new(ServiceRejected::new(Service::CdnDownload, 7));
        assert_eq!(login_failure_result(&error)["service"], "other");
        // Text that only looks like a rejection carries no code.
        let result = login_failure_result(&anyhow::anyhow!("Saved-device login returned -100"));
        assert_eq!(result["code"], "login_failed");
        assert!(result.get("service").is_none());
        assert!(result.get("serviceCode").is_none());
    }

    #[test]
    fn a_failed_sign_in_names_the_local_fault_that_ended_it() {
        use wechat_profile::ProfileError;
        let limit = || {
            let code = if cfg!(windows) { 10024 } else { libc::EMFILE };
            std::io::Error::from_raw_os_error(code)
        };
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        for (error, code) in [
            (limit().into(), "too_many_open_files"),
            // More useful than `profile_io_failed`, which this would report.
            (
                password_admission_error(ProfileError::Io(limit())),
                "too_many_open_files",
            ),
            (full.into(), "local_storage_failed"),
            // A profile problem that already has a code keeps it.
            (
                password_admission_error(ProfileError::Database),
                "profile_database_unavailable",
            ),
        ] {
            assert_eq!(login_failure_result(&error)["code"], code, "{error:?}");
        }
    }
}
