//! Authenticated, stateless Streamable HTTP for the existing mailbox only.
mod auth;
use crate::mailbox::MailboxServer;
pub use auth::OAuthConfig;
use auth::{AuthError, OAuthVerifier, TokenVerifier};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpConfig {
    pub oauth: OAuthConfig,
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    #[serde(default)]
    pub events: Option<crate::events::EventConfig>,
}
struct Gate {
    verifier: Arc<dyn TokenVerifier>,
    config: HttpConfig,
    challenge: HeaderValue,
    permits: Semaphore,
    events_enabled: bool,
}
pub fn router(
    config: HttpConfig,
    mut mailbox: MailboxServer,
    introspection_secret: String,
) -> Result<(Router, Option<Arc<crate::events::Events>>), &'static str> {
    if let Some(events) = &config.events {
        let identity =
            serde_json::to_string(&(&config.oauth.issuer, &config.oauth.allowed_subject))
                .map_err(|_| "Invalid event identity")?;
        mailbox.events = Some(crate::events::Events::new(
            mailbox.store.clone(),
            mailbox.token.clone(),
            &identity,
            events.clone(),
        )?);
    }
    let events = mailbox.events.clone();
    let verifier = OAuthVerifier::new(config.oauth.clone(), introspection_secret)
        .map_err(|_| "Invalid OAuth configuration")?;
    Ok((build(config, mailbox, Arc::new(verifier))?, events))
}
fn build(
    config: HttpConfig,
    mailbox: MailboxServer,
    verifier: Arc<dyn TokenVerifier>,
) -> Result<Router, &'static str> {
    config
        .oauth
        .validate()
        .map_err(|_| "Invalid OAuth configuration")?;
    if config.allowed_hosts.is_empty()
        || config.allowed_hosts.len() > 16
        || config.allowed_hosts.iter().any(|h| {
            h.is_empty()
                || h.len() > 256
                || h.contains('*')
                || h.parse::<::http::uri::Authority>().is_err()
        })
        || config.allowed_origins.len() > 16
        || config.allowed_origins.iter().any(|o| {
            !auth::https(o)
                || reqwest::Url::parse(o).is_ok_and(|u| u.origin().ascii_serialization() != *o)
        })
    {
        return Err("Invalid HTTP host/origin allowlist");
    }
    let mut resource =
        reqwest::Url::parse(&config.oauth.resource).map_err(|_| "Invalid resource URL")?;
    let metadata_path = format!(
        "/.well-known/oauth-protected-resource{}",
        resource.path().trim_end_matches('/')
    );
    resource.set_path(&metadata_path);
    let challenge=HeaderValue::from_str(&format!("Bearer resource_metadata=\"{resource}\", error=\"invalid_token\", error_description=\"A valid access token is required\"")).map_err(|_|"Invalid OAuth challenge URL")?;
    let metadata = serde_json::json!({"resource":config.oauth.resource,"authorization_servers":[config.oauth.issuer],"scopes_supported":config.oauth.required_scopes,"bearer_methods_supported":["header"]});
    let events_enabled = mailbox.events.is_some();
    let mailbox = mailbox.with_oauth_scopes(config.oauth.required_scopes.clone());
    let mut sdk = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    sdk.allowed_hosts = config.allowed_hosts.clone();
    sdk.allowed_origins = config.allowed_origins.clone();
    let service = StreamableHttpService::new(
        move || Ok(mailbox.clone()),
        Arc::new(LocalSessionManager::default()),
        sdk,
    );
    let metadata_again = metadata.clone();
    let mut routes = Router::new().nest_service("/mcp", service).route(
        "/.well-known/oauth-protected-resource",
        get(move || async move { Json(metadata_again) }),
    );
    if metadata_path != "/.well-known/oauth-protected-resource" {
        routes = routes.route(&metadata_path, get(move || async move { Json(metadata) }));
    }
    let gate = Arc::new(Gate {
        verifier,
        config,
        challenge,
        permits: Semaphore::new(8),
        events_enabled,
    });
    Ok(routes.layer(middleware::from_fn_with_state(gate, guard)))
}
fn denied(gate: &Gate, error: AuthError) -> Response {
    if error == AuthError::Unavailable {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut response = if error == AuthError::InsufficientScope {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNAUTHORIZED
    }
    .into_response();
    let value = if error == AuthError::InsufficientScope {
        HeaderValue::from_str(
            &gate
                .challenge
                .to_str()
                .unwrap_or_default()
                .replace("invalid_token", "insufficient_scope"),
        )
        .unwrap_or_else(|_| gate.challenge.clone())
    } else {
        gate.challenge.clone()
    };
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, value);
    response
}
async fn guard(State(gate): State<Arc<Gate>>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    if headers.get_all(header::HOST).iter().count() != 1
        || !host.is_some_and(|h| {
            gate.config
                .allowed_hosts
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(h))
        })
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if headers.get_all(header::ORIGIN).iter().count() > 1
        || headers.get(header::ORIGIN).is_some_and(|origin| {
            !origin.to_str().is_ok_and(|o| {
                gate.config
                    .allowed_origins
                    .iter()
                    .any(|allowed| allowed == o)
            })
        })
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(_permit) = gate.permits.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        if request
            .uri()
            .path()
            .starts_with("/.well-known/oauth-protected-resource")
        {
            return next.run(request).await;
        }
        if request.uri().query().is_some() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let headers = request.headers();
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
            return denied(&gate, AuthError::InvalidToken);
        }
        let Some((scheme, token)) = headers
            .get(header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.split_once(' '))
        else {
            return denied(&gate, AuthError::InvalidToken);
        };
        if !scheme.eq_ignore_ascii_case("Bearer")
            || token.is_empty()
            || token.len() > 8192
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
        {
            return denied(&gate, AuthError::InvalidToken);
        }
        let token = token.to_owned();
        let (parts, body) = request.into_parts();
        let Ok(bytes) = to_bytes(body, 128 * 1024).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        if let Err(error) = gate.verifier.verify(&token).await {
            return denied(&gate, error);
        }
        let advertise_events = gate.events_enabled
            && serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| {
                matches!(
                    v.get("method").and_then(serde_json::Value::as_str),
                    Some("initialize" | "server/discover")
                )
            });
        let response = next
            .run(Request::from_parts(parts, Body::from(bytes)))
            .await;
        let (mut parts, body) = response.into_parts();
        let Ok(bytes) = to_bytes(body, 8 * 1024 * 1024).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let bytes = if advertise_events {
            match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(mut value) if value.pointer("/result/capabilities").is_some() => {
                    value["result"]["capabilities"]["events"] = serde_json::json!({});
                    parts.headers.remove(header::CONTENT_LENGTH);
                    match serde_json::to_vec(&value) {
                        Ok(bytes) => bytes.into(),
                        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                    }
                }
                _ => bytes,
            }
        } else {
            bytes
        };
        parts
            .headers
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Response::from_parts(parts, Body::from(bytes))
    })
    .await;
    result.unwrap_or_else(|_| StatusCode::GATEWAY_TIMEOUT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_core::workspace::{Permission, WorkspaceRoot};
    use bridge_protocol::*;
    use bridge_store::{Store, credentials::CredentialScope, messages::MailboxLimits};
    use tower::ServiceExt;

    struct Verifier;
    impl TokenVerifier for Verifier {
        fn verify<'a>(
            &'a self,
            token: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>>
        {
            Box::pin(async move {
                match token {
                    "valid" => Ok(()),
                    "scope" => Err(AuthError::InsufficientScope),
                    "down" => Err(AuthError::Unavailable),
                    _ => Err(AuthError::InvalidToken),
                }
            })
        }
    }
    async fn request(
        app: &Router,
        token: Option<&str>,
        host: &str,
        origin: Option<&str>,
        path: &str,
        body: String,
    ) -> Response {
        let mut request = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", host)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body)
            && let Some(version) = value
                .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
                .and_then(serde_json::Value::as_str)
        {
            request = request.header("mcp-protocol-version", version);
            if let Some(method) = value["method"].as_str() {
                request = request.header("mcp-method", method);
            }
        }
        if let Some(t) = token {
            request = request.header("authorization", format!("Bearer {t}"));
        }
        if let Some(o) = origin {
            request = request.header("origin", o);
        }
        app.clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap()
    }
    #[tokio::test]
    async fn authenticated_http_uses_real_mailbox_and_rechecks_revocation() {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let temp = builder.tempdir().unwrap();
        let store = Arc::new(
            Store::open(&temp.path().join("state.sqlite"))
                .await
                .unwrap(),
        );
        let owner = PrincipalId::new();
        let workspace = WorkspaceId::new();
        let service = ServiceId::new();
        store
            .configure_workspace(
                owner,
                workspace,
                &WorkspaceRoot::open(temp.path()).unwrap(),
                0,
            )
            .await
            .unwrap();
        store
            .register(
                owner,
                &Service {
                    id: service,
                    owner,
                    name: "fixture".into(),
                    kind: ServiceKind::Service,
                    capabilities: Capabilities::default(),
                },
            )
            .await
            .unwrap();
        store
            .set_workspace_grant(owner, workspace, service, Permission::Read, true, 0)
            .await
            .unwrap();
        store
            .set_workspace_grant(owner, workspace, service, Permission::Message, true, 0)
            .await
            .unwrap();
        let now = crate::mailbox::now_ms().unwrap();
        let credential = store
            .issue_mailbox_credential(
                &CredentialScope {
                    owner,
                    workspace_id: workspace,
                    service_id: service,
                    send_to: None,
                    can_read: true,
                    expires_ms: now + 60_000,
                },
                now,
            )
            .await
            .unwrap();
        let mut mailbox = MailboxServer::new(
            store.clone(),
            credential.secret().into(),
            MailboxLimits::default(),
        )
        .await
        .unwrap();
        mailbox.events = Some(
            crate::events::Events::new(
                store.clone(),
                credential.secret().into(),
                "fixture",
                crate::events::EventConfig {
                    allowed_callback_hosts: vec!["callback.example".into()],
                },
            )
            .unwrap(),
        );
        let config = HttpConfig {
            oauth: OAuthConfig {
                issuer: "https://issuer.example".into(),
                resource: "https://bridge.example/mcp".into(),
                introspection_endpoint: "https://issuer.example/introspect".into(),
                introspection_client_id: "fixture".into(),
                allowed_subject: "operator".into(),
                required_scopes: vec!["osmosis.mailbox".into()],
            },
            allowed_hosts: vec!["bridge.example".into()],
            allowed_origins: vec![],
            events: None,
        };
        let app = build(config, mailbox, Arc::new(Verifier)).unwrap();
        let initialize = serde_json::json!({"jsonrpc":"2.0","id":99,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}).to_string();
        let response = request(
            &app,
            Some("valid"),
            "bridge.example",
            None,
            "/mcp",
            initialize,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let result: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(
            result["result"]["capabilities"]["events"],
            serde_json::json!({})
        );
        let discover = serde_json::json!({"jsonrpc":"2.0","id":101,"method":"server/discover","params":{"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{},
            "io.modelcontextprotocol/clientInfo":{"name":"modern-fixture","version":"1"}
        }}}).to_string();
        let response = request(
            &app,
            Some("valid"),
            "bridge.example",
            None,
            "/mcp",
            discover,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let result: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(
            result["result"]["capabilities"]["events"],
            serde_json::json!({})
        );
        let list = serde_json::json!({"jsonrpc":"2.0","id":100,"method":"events/list","params":{}})
            .to_string();
        let response = request(&app, Some("valid"), "bridge.example", None, "/mcp", list).await;
        let result: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(result["result"]["events"][0]["name"], "message.created");
        let metadata = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/.well-known/oauth-protected-resource/mcp")
                    .header("host", "bridge.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(metadata.status(), StatusCode::OK);
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#.to_string();
        for (token, status) in [
            (None, 401),
            (Some("invalid"), 401),
            (Some("scope"), 403),
            (Some("down"), 503),
        ] {
            let response = request(&app, token, "bridge.example", None, "/mcp", body.clone()).await;
            assert_eq!(response.status().as_u16(), status);
            if status == 401 {
                assert!(
                    response.headers()[header::WWW_AUTHENTICATE]
                        .to_str()
                        .unwrap()
                        .contains("resource_metadata")
                );
            }
        }
        assert_eq!(
            request(
                &app,
                Some("valid"),
                "evil.example",
                None,
                "/mcp",
                body.clone()
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            request(
                &app,
                Some("valid"),
                "bridge.example",
                Some("https://evil.example"),
                "/mcp",
                body.clone()
            )
            .await
            .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            request(
                &app,
                Some("valid"),
                "bridge.example",
                None,
                "/mcp?token=valid",
                body.clone()
            )
            .await
            .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            request(
                &app,
                Some("valid"),
                "bridge.example",
                None,
                "/mcp",
                "x".repeat(128 * 1024 + 1)
            )
            .await
            .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let response = request(
            &app,
            Some("valid"),
            "bridge.example",
            None,
            "/mcp",
            body.clone(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(response.headers().get("mcp-session-id").is_none());
        let data: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(data["result"]["tools"][0]["name"], "read_messages");
        assert_eq!(
            data["result"]["tools"][0]["_meta"]["securitySchemes"][0]["type"],
            "oauth2"
        );
        let info_request = serde_json::json!({"jsonrpc":"2.0","id":102,"method":"tools/call","params":{"name":"get_connection_info","arguments":{}}}).to_string();
        let response = request(
            &app,
            Some("valid"),
            "bridge.example",
            None,
            "/mcp",
            info_request,
        )
        .await;
        let info: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(
            info["result"]["structuredContent"]["workspace_id"],
            workspace.to_string()
        );
        assert_eq!(
            info["result"]["structuredContent"]["recipient"],
            service.to_string()
        );
        assert_eq!(
            info["result"]["structuredContent"]["event_subscriptions_available"],
            true
        );
        assert_eq!(
            info["result"]["structuredContent"]["automatic_project_updates"],
            false
        );
        let read = serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_messages","arguments":bridge_protocol::requests::ReadMessages { workspace_id: workspace, recipient: service, page: bridge_protocol::requests::Pagination::default() }}}).to_string();
        let response = request(
            &app,
            Some("valid"),
            "bridge.example",
            None,
            "/mcp",
            read.clone(),
        )
        .await;
        let result: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(
            result["result"]["structuredContent"]["items"],
            serde_json::json!([])
        );
        store
            .revoke_mailbox_credential(owner, credential.id, now)
            .await
            .unwrap();
        let response = request(&app, Some("valid"), "bridge.example", None, "/mcp", body).await;
        let data: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert!(data.get("error").is_some(), "{data}");
    }
}
