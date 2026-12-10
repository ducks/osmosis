//! RFC 7662 validation via an established provider. No authorization server is implemented here.
use oauth2::{
    AccessToken, ClientId, ClientSecret, IntrospectionUrl, TokenIntrospectionResponse,
    basic::{BasicClient, BasicTokenIntrospectionResponse, BasicTokenType},
};
use serde::Deserialize;
use std::{
    future::Future,
    pin::Pin,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthConfig {
    pub issuer: String,
    pub resource: String,
    pub introspection_endpoint: String,
    pub introspection_client_id: String,
    /// Exact provider subject allowed to use this one mailbox binding. Not an email claim.
    pub allowed_subject: String,
    pub required_scopes: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthError {
    InvalidToken,
    InsufficientScope,
    Unavailable,
}
pub(crate) trait TokenVerifier: Send + Sync {
    fn verify<'a>(
        &'a self,
        token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), AuthError>> + Send + 'a>>;
}
pub(crate) struct OAuthVerifier {
    config: OAuthConfig,
    secret: String,
    http: reqwest::Client,
}
pub(crate) fn https(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
    })
}
impl OAuthConfig {
    pub(crate) fn validate(&self) -> Result<(), AuthError> {
        if !https(&self.issuer)
            || !https(&self.resource)
            || !https(&self.introspection_endpoint)
            || self.issuer.len() > 2048
            || self.resource.len() > 2048
            || self.introspection_endpoint.len() > 2048
            || self.allowed_subject.is_empty()
            || self.allowed_subject.len() > 512
            || self.introspection_client_id.is_empty()
            || self.introspection_client_id.len() > 512
            || self.required_scopes.is_empty()
            || self.required_scopes.len() > 16
            || self.required_scopes.iter().any(|s| {
                s.is_empty()
                    || s.len() > 128
                    || !s.bytes().all(|b| {
                        b == 0x21 || (0x23..=0x5b).contains(&b) || (0x5d..=0x7e).contains(&b)
                    })
            })
        {
            return Err(AuthError::Unavailable);
        }
        Ok(())
    }
}
impl OAuthVerifier {
    pub(crate) fn new(config: OAuthConfig, secret: String) -> Result<Self, AuthError> {
        config.validate()?;
        if secret.is_empty() || secret.len() > 4096 {
            return Err(AuthError::Unavailable);
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| AuthError::Unavailable)?;
        Ok(Self {
            config,
            secret,
            http,
        })
    }
    fn claims(&self, claims: &BasicTokenIntrospectionResponse, now: i64) -> Result<(), AuthError> {
        if !claims.active()
            || claims.iss() != Some(self.config.issuer.as_str())
            || claims.sub() != Some(self.config.allowed_subject.as_str())
            || !claims
                .aud()
                .is_some_and(|aud| aud.contains(&self.config.resource))
            || claims.exp().is_none_or(|exp| exp.timestamp() <= now)
            || claims.nbf().is_some_and(|nbf| nbf.timestamp() > now)
            || claims.iat().is_some_and(|iat| iat.timestamp() > now)
            || claims.token_type() != Some(&BasicTokenType::Bearer)
        {
            return Err(AuthError::InvalidToken);
        }
        if !self.config.required_scopes.iter().all(|required| {
            claims
                .scopes()
                .is_some_and(|scopes| scopes.iter().any(|s| s.as_str() == required))
        }) {
            return Err(AuthError::InsufficientScope);
        }
        Ok(())
    }
}
impl TokenVerifier for OAuthVerifier {
    fn verify<'a>(
        &'a self,
        token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let client =
                BasicClient::new(ClientId::new(self.config.introspection_client_id.clone()))
                    .set_client_secret(ClientSecret::new(self.secret.clone()))
                    .set_introspection_url(
                        IntrospectionUrl::new(self.config.introspection_endpoint.clone())
                            .map_err(|_| AuthError::Unavailable)?,
                    );
            // oauth2 handles RFC form encoding and client authentication. This HTTP
            // adapter additionally bounds response bodies and never follows redirects.
            let transport = self.http.clone();
            let http = move |request: oauth2::HttpRequest| {
                let transport = transport.clone();
                async move {
                    let request: reqwest::Request =
                        request.try_into().map_err(|_| AuthError::Unavailable)?;
                    let mut response = transport
                        .execute(request)
                        .await
                        .map_err(|_| AuthError::Unavailable)?;
                    if response.content_length().is_some_and(|n| n > 64 * 1024) {
                        return Err(AuthError::Unavailable);
                    }
                    let mut builder = ::http::Response::builder().status(response.status());
                    for (name, value) in response.headers() {
                        builder = builder.header(name, value);
                    }
                    let mut bytes = Vec::new();
                    while let Some(chunk) =
                        response.chunk().await.map_err(|_| AuthError::Unavailable)?
                    {
                        if bytes.len() + chunk.len() > 64 * 1024 {
                            return Err(AuthError::Unavailable);
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    builder.body(bytes).map_err(|_| AuthError::Unavailable)
                }
            };
            let claims = client
                .introspect(&AccessToken::new(token.into()))
                .request_async(&http)
                .await
                .map_err(|_| AuthError::Unavailable)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_secs()).ok())
                .ok_or(AuthError::Unavailable)?;
            self.claims(&claims, now)
        })
    }
}
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OAuth authorization failed")
    }
}
impl std::error::Error for AuthError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn verifier() -> OAuthVerifier {
        OAuthVerifier::new(
            OAuthConfig {
                issuer: "https://issuer.example".into(),
                resource: "https://bridge.example/mcp".into(),
                introspection_endpoint: "https://issuer.example/introspect".into(),
                introspection_client_id: "resource-server".into(),
                allowed_subject: "operator-subject".into(),
                required_scopes: vec!["osmosis.mailbox".into()],
            },
            "PRIVATE CLIENT SECRET".into(),
        )
        .unwrap()
    }
    fn claims() -> serde_json::Value {
        json!({"active":true,"iss":"https://issuer.example","aud":["https://bridge.example/mcp"],"sub":"operator-subject","exp":200,"iat":50,"nbf":50,"scope":"osmosis.mailbox","token_type":"Bearer"})
    }
    #[test]
    fn validates_every_identity_time_and_scope_boundary() {
        let verifier = verifier();
        assert!(
            verifier
                .claims(&serde_json::from_value(claims()).unwrap(), 100)
                .is_ok()
        );
        for (key, value) in [
            ("active", json!(false)),
            ("iss", json!("https://other.example")),
            ("sub", json!("another-user")),
            ("aud", json!("https://other.example/mcp")),
            ("exp", json!(100)),
            ("nbf", json!(101)),
            ("iat", json!(101)),
            ("token_type", json!("refresh_token")),
            ("scope", json!("unrelated")),
        ] {
            let mut c = claims();
            c[key] = value;
            assert!(
                verifier
                    .claims(&serde_json::from_value(c).unwrap(), 100)
                    .is_err(),
                "{key}"
            );
        }
        for key in ["iss", "aud", "sub", "exp", "scope", "token_type"] {
            let mut c = claims();
            c.as_object_mut().unwrap().remove(key);
            assert!(
                verifier
                    .claims(&serde_json::from_value(c).unwrap(), 100)
                    .is_err(),
                "missing {key}"
            );
        }
    }
    #[test]
    fn endpoints_must_use_https_without_credentials_or_fragments() {
        for value in [
            "http://issuer.example",
            "https://user:secret@issuer.example",
            "https://issuer.example/#fragment",
            "https://issuer.example/?token=secret",
        ] {
            assert!(!https(value));
        }
    }
}
