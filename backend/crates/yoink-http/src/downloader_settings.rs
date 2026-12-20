//! Existing frontend downloader settings contract, authenticated caller only.
use crate::auth::{ApiError, AuthState, authenticated_id, no_store};
use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
};
use yoink_downloads::{DownloadError, UserSettingsPatch};

pub(crate) fn router() -> Router<AuthState> {
    Router::new()
        .route("/api/v1/dl/settings", get(read).patch(patch))
        .route(
            "/api/v1/dl/admin/settings",
            get(admin_read).patch(admin_patch),
        )
}
async fn admin_read(
    State(s): State<AuthState>,
    h: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let service = s.service()?;
    let actor = authenticated_id(service, &h)?;
    Ok(no_store(
        service.identities.downloader_admin_settings(actor).await?,
    ))
}
async fn admin_patch(
    State(s): State<AuthState>,
    h: HeaderMap,
    body: Result<Json<yoink_domain::downloader_settings::DownloaderSettingsPatch>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let service = s.service()?;
    let actor = authenticated_id(service, &h)?;
    let Json(body) = body.map_err(|_| invalid())?;
    Ok(no_store(
        service
            .identities
            .patch_downloader_admin_settings(actor, &body)
            .await?,
    ))
}
fn invalid() -> ApiError {
    ApiError(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Invalid downloader settings",
    )
}
fn map_error(e: DownloadError) -> ApiError {
    match e {
        DownloadError::Denied => ApiError(StatusCode::FORBIDDEN, "Access denied"),
        DownloadError::Conflict => ApiError(StatusCode::CONFLICT, "Settings changed; reload"),
        DownloadError::InvalidPreferences => invalid(),
        _ => ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Downloader settings unavailable",
        ),
    }
}
fn settings_response(value: yoink_downloads::UserSettings) -> impl IntoResponse {
    // Compression proxies can weaken or remove the standard ETag.
    let tag = format!("\"{}\"", value.revision);
    (
        [("etag", tag.clone()), ("x-settings-etag", tag)],
        no_store(value),
    )
}
async fn read(State(s): State<AuthState>, h: HeaderMap) -> Result<impl IntoResponse, ApiError> {
    let actor = authenticated_id(s.service()?, &h)?;
    let value = s
        .downloader_settings()?
        .user_settings(actor as u64)
        .await
        .map_err(map_error)?;
    Ok(settings_response(value))
}
async fn patch(
    State(s): State<AuthState>,
    h: HeaderMap,
    body: Result<Json<UserSettingsPatch>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let actor = authenticated_id(s.service()?, &h)?;
    let Json(body) = body.map_err(|_| invalid())?;
    let revision = h
        .get("if-match")
        .map(|v| {
            let text = v.to_str().map_err(|_| invalid())?.trim_matches('"');
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            text.parse::<i64>().map_err(|_| invalid())
        })
        .transpose()?;
    let value = s
        .downloader_settings()?
        .patch_user_settings(actor as u64, body, revision)
        .await
        .map_err(map_error)?;
    Ok(settings_response(value))
}
