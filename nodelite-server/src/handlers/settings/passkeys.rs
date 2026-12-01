//! 账户通行密钥（Passkey / WebAuthn）注册与注销设置路由。

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tracing::error;
use uuid::Uuid;
use webauthn_rs::prelude::RegisterPublicKeyCredential;

use crate::AppState;
use crate::auth::{TWO_FACTOR_AUTH_COOKIE, cookie_value};
use crate::passkeys::PasskeyError;

use super::security::settings_confirmation_error_for_sensitive_action;
use super::{
    DeletePasskeyRequest, SettingsActionResponse, StartPasskeyRegistrationRequest,
    settings_json_error,
};

/// 在完成二次密码/TOTP 确认后发起 Passkey 注册流程。
pub(crate) async fn start_passkey_registration(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StartPasskeyRegistrationRequest>,
) -> Response {
    let (username, session_binding) =
        match confirmed_passkey_session(&state, &headers, &request).await {
            Ok(values) => values,
            Err(response) => return *response,
        };
    match state
        .passkeys
        .start_registration(&username, &session_binding, &request.label)
    {
        Ok(challenge) => Json(challenge).into_response(),
        Err(error) => passkey_operation_error("start registration", error),
    }
}

/// 完成绑定到当前 2FA 认证会话的 Passkey 注册仪式。
pub(crate) async fn finish_passkey_registration(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(response): Json<RegisterPublicKeyCredential>,
) -> Response {
    let Some(session_binding) = authenticated_session_binding(&state, &headers) else {
        return settings_json_error(
            StatusCode::UNAUTHORIZED,
            "authenticated session is required",
        );
    };
    if !state
        .two_factor_sessions
        .sensitive_action_confirmed(&session_binding, true)
    {
        return settings_json_error(StatusCode::PRECONDITION_REQUIRED, "reauth_required");
    }
    let sessions = state.two_factor_sessions.clone();
    let binding = session_binding.clone();
    let still_confirmed = move || sessions.sensitive_action_confirmed(&binding, true);
    match state
        .passkeys
        .finish_registration(&session_binding, &response, still_confirmed)
        .await
    {
        Ok(summary) => (StatusCode::CREATED, Json(summary)).into_response(),
        Err(error) => passkey_operation_error("finish registration", error),
    }
}

/// 在完成二次密码/TOTP 确认后注销指定的 Passkey 凭据。
pub(crate) async fn delete_passkey(
    State(state): State<AppState>,
    Path(passkey_id): Path<Uuid>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<DeletePasskeyRequest>,
) -> Response {
    let current_auth = {
        let auth = state.readonly_auth.read().await;
        auth.config.clone()
    };
    let Some(current_auth) = current_auth else {
        return settings_json_error(StatusCode::CONFLICT, "readonly auth is not enabled");
    };
    let target_id = passkey_id.to_string();
    if !current_auth.enable_2fa {
        super::record_management_action(
            &state,
            peer,
            &headers,
            &current_auth.username,
            "passkey_delete",
            Some(("passkey", &target_id)),
            false,
        )
        .await;
        return settings_json_error(
            StatusCode::CONFLICT,
            "enable two-factor authentication before managing passkeys",
        );
    }
    if authenticated_session_binding(&state, &headers).is_none() {
        super::record_management_action(
            &state,
            peer,
            &headers,
            &current_auth.username,
            "passkey_delete",
            Some(("passkey", &target_id)),
            false,
        )
        .await;
        return settings_json_error(
            StatusCode::UNAUTHORIZED,
            "authenticated session is required",
        );
    }
    if let Some(response) = settings_confirmation_error_for_sensitive_action(
        &state,
        &current_auth,
        &headers,
        request.current_password.as_deref(),
        request.code.as_deref(),
    ) {
        if response.status() == StatusCode::FORBIDDEN {
            super::record_management_action(
                &state,
                peer,
                &headers,
                &current_auth.username,
                "passkey_delete",
                Some(("passkey", &target_id)),
                false,
            )
            .await;
        }
        return response;
    }
    match state.passkeys.delete(passkey_id).await {
        Ok(()) => {
            super::record_management_action(
                &state,
                peer,
                &headers,
                &current_auth.username,
                "passkey_deleted",
                Some(("passkey", &target_id)),
                true,
            )
            .await;
            Json(SettingsActionResponse {
                ok: true,
                message: "passkey removed".to_string(),
            })
            .into_response()
        }
        Err(PasskeyError::CredentialNotFound) => {
            super::record_management_action(
                &state,
                peer,
                &headers,
                &current_auth.username,
                "passkey_delete",
                Some(("passkey", &target_id)),
                false,
            )
            .await;
            settings_json_error(StatusCode::NOT_FOUND, "passkey not found")
        }
        Err(error) => {
            super::record_management_action(
                &state,
                peer,
                &headers,
                &current_auth.username,
                "passkey_delete",
                Some(("passkey", &target_id)),
                false,
            )
            .await;
            passkey_operation_error("remove passkey", error)
        }
    }
}

async fn confirmed_passkey_session(
    state: &AppState,
    headers: &HeaderMap,
    request: &StartPasskeyRegistrationRequest,
) -> Result<(String, String), Box<Response>> {
    let current_auth = {
        let auth = state.readonly_auth.read().await;
        auth.config.clone()
    };
    let Some(current_auth) = current_auth else {
        return Err(Box::new(settings_json_error(
            StatusCode::CONFLICT,
            "readonly auth is not enabled",
        )));
    };
    if !current_auth.enable_2fa {
        return Err(Box::new(settings_json_error(
            StatusCode::CONFLICT,
            "enable two-factor authentication before adding a passkey",
        )));
    }
    let Some(session_binding) = authenticated_session_binding(state, headers) else {
        return Err(Box::new(settings_json_error(
            StatusCode::UNAUTHORIZED,
            "authenticated session is required",
        )));
    };
    if let Some(response) = settings_confirmation_error_for_sensitive_action(
        state,
        &current_auth,
        headers,
        request.current_password.as_deref(),
        request.code.as_deref(),
    ) {
        return Err(Box::new(response));
    }
    Ok((current_auth.username, session_binding))
}

fn authenticated_session_binding(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = cookie_value(headers, TWO_FACTOR_AUTH_COOKIE)?;
    state
        .two_factor_sessions
        .is_authenticated(&token)
        .then_some(token)
}

fn passkey_operation_error(operation: &str, error: PasskeyError) -> Response {
    match error {
        PasskeyError::InsecureOrigin => settings_json_error(
            StatusCode::CONFLICT,
            "passkeys require server.public_base_url to use https://",
        ),
        PasskeyError::InvalidLabel => {
            settings_json_error(StatusCode::BAD_REQUEST, "invalid passkey label")
        }
        PasskeyError::CredentialLimit => settings_json_error(
            StatusCode::CONFLICT,
            "the maximum number of passkeys has been reached",
        ),
        PasskeyError::ReauthRequired => {
            settings_json_error(StatusCode::PRECONDITION_REQUIRED, "reauth_required")
        }
        PasskeyError::RegistrationExpired => settings_json_error(
            StatusCode::UNAUTHORIZED,
            "passkey registration has expired; try again",
        ),
        PasskeyError::Operation | PasskeyError::DuplicateCredential => settings_json_error(
            StatusCode::BAD_REQUEST,
            "passkey registration was not accepted",
        ),
        error => {
            error!(error = ?error, operation, "passkey settings operation failed");
            settings_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "passkey operation failed",
            )
        }
    }
}
