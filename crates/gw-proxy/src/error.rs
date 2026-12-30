use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use gw_core::TelemetrySink;
use gw_vault::SecretRedactor;
use serde_json::json;
use thiserror::Error;

/// Public server startup / runtime errors for `gw-proxy`.
#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("failed to bind {addr}: {source}")]
    Bind {
        addr: String,
        source: std::io::Error,
    },
    #[error("axum server error: {0}")]
    Serve(std::io::Error),
}

/// Internal HTTP API error formatted as a scrubbed OpenAI-compatible JSON envelope.
#[derive(Debug)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub error_type: &'static str,
    pub message: String,
    pub headers: HeaderMap,
}

impl ApiError {
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code,
            error_type: "invalid_request_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code,
            error_type: "authentication_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code,
            error_type: "permission_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code,
            error_type: "not_found_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code,
            error_type: "conflict_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn too_many_requests(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            code,
            error_type: "rate_limit_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn service_unavailable(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code,
            error_type: "service_unavailable_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn bad_gateway(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            code,
            error_type: "upstream_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            error_type: "server_error",
            message: message.into(),
            headers: HeaderMap::new(),
        }
    }

    pub fn with_headers(mut self, headers: HeaderMap) -> Self {
        self.headers = headers;
        self
    }

    pub fn into_scrubbed_response(
        self,
        redactor: &SecretRedactor,
        telemetry: Option<&TelemetrySink>,
    ) -> Response {
        let (scrubbed_msg, redactions) = redactor.redact_and_count(&self.message);
        if redactions > 0 {
            if let Some(sink) = telemetry {
                sink.increment_redactions(redactions);
            }
        }
        let body = json!({
            "error": {
                "message": scrubbed_msg,
                "type": self.error_type,
                "param": serde_json::Value::Null,
                "code": self.code,
            }
        });
        let mut response = (self.status, Json(body)).into_response();
        for (name, val) in &self.headers {
            response.headers_mut().insert(name, val.clone());
        }
        response
    }
}
