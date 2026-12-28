//! Tern Surface Protocol (TSP) `hello` capability negotiation handshake.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{TspLiveError, TspLiveLimits};
use crate::tsp::{
    TSP_DEFAULT_APC_LIMIT, TSP_DEFAULT_CREDITS, TSP_VERSION, TspFrame, TspVerb,
    encode_tsp_frame_with_limit, sanitize_single_line,
};

/// Maximum capabilities listed in a `hello` reply (`CS-37`).
pub const MAX_HELLO_CAPABILITY_ITEMS: usize = 64;

/// Maximum negotiated in-flight credits accepted from a peer (`CS-37`).
pub const MAX_NEGOTIATED_CREDITS: usize = 32;

/// Lifecycle state of the TSP `hello` handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HelloHandshakeState {
    /// No query sent and no peer reply observed yet.
    #[default]
    Idle,
    /// Outbound `hello` query frame has been emitted; awaiting peer reply.
    QuerySent,
    /// Optimistically assumed capabilities pending confirmed peer reply.
    Assumed,
    /// Peer replied with a compatible protocol version and negotiated limits.
    Confirmed,
    /// Peer replied with an unsupported protocol version.
    Unsupported,
}

/// Sanitized, limit-clamped capabilities negotiated during a TSP `hello` exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TspHelloCapabilities {
    pub protocol_version: u32,
    pub terminal_name: String,
    pub supported_kinds: Vec<String>,
    pub features: Vec<String>,
    pub apc_limit: usize,
    pub credits: usize,
    pub columns: u16,
    pub dark: bool,
    pub reduce_motion: bool,
}

impl TspHelloCapabilities {
    /// Whether the negotiated peer advertised `feature`.
    pub fn supports_feature(&self, feature: &str) -> bool {
        self.features.iter().any(|item| item == feature)
    }

    /// Whether the negotiated peer supports widget kind `kind`.
    pub fn supports_kind(&self, kind: &str) -> bool {
        self.supported_kinds.iter().any(|item| item == kind)
    }
}

/// Stateful Tern Surface Protocol `hello` handshake manager.
#[derive(Debug, Clone)]
pub struct TspHelloHandshake {
    app_name: String,
    app_version: Option<String>,
    advertised_features: Vec<String>,
    limits: TspLiveLimits,
    state: HelloHandshakeState,
    negotiated: Option<TspHelloCapabilities>,
}

impl Default for TspHelloHandshake {
    fn default() -> Self {
        Self::new(
            "oms",
            None,
            vec![
                "edit".to_owned(),
                "undo".to_owned(),
                "send".to_owned(),
                "blobs".to_owned(),
            ],
            TspLiveLimits::default(),
        )
    }
}

impl TspHelloHandshake {
    /// Construct a handshake controller with sanitized application metadata and bounded limits.
    pub fn new(
        app_name: &str,
        app_version: Option<&str>,
        advertised_features: Vec<String>,
        limits: TspLiveLimits,
    ) -> Self {
        let clean_app = sanitize_single_line(app_name);
        let app_name = if clean_app.is_empty() {
            "oms".to_owned()
        } else {
            clean_app
        };
        let app_version = app_version
            .map(sanitize_single_line)
            .filter(|ver| !ver.is_empty());
        let advertised_features = sanitize_string_list(advertised_features);

        Self {
            app_name,
            app_version,
            advertised_features,
            limits: limits.sanitized(),
            state: HelloHandshakeState::Idle,
            negotiated: None,
        }
    }

    /// Current handshake lifecycle state.
    pub const fn state(&self) -> HelloHandshakeState {
        self.state
    }

    /// Negotiated (or optimistically assumed) peer capabilities, if available.
    pub const fn negotiated(&self) -> Option<&TspHelloCapabilities> {
        self.negotiated.as_ref()
    }

    /// Effective APC body byte limit clamped to the local safety cap (`CS-37`).
    pub fn effective_apc_limit(&self) -> usize {
        self.negotiated.as_ref().map_or(
            self.limits.max_apc_body_bytes.min(TSP_DEFAULT_APC_LIMIT),
            |caps| caps.apc_limit.min(self.limits.max_apc_body_bytes),
        )
    }

    /// Effective flow-control credit window clamped to `[1, MAX_NEGOTIATED_CREDITS]`.
    pub fn effective_credits(&self) -> usize {
        self.negotiated
            .as_ref()
            .map_or(TSP_DEFAULT_CREDITS, |caps| caps.credits)
            .clamp(1, MAX_NEGOTIATED_CREDITS)
    }

    /// Whether the negotiated peer supports `feature`.
    pub fn supports_feature(&self, feature: &str) -> bool {
        self.negotiated
            .as_ref()
            .is_some_and(|caps| caps.supports_feature(feature))
    }

    /// Build the outbound `hello` query frame and transition state to `QuerySent` when idle.
    pub fn build_query_frame(&mut self) -> TspFrame {
        if self.state == HelloHandshakeState::Idle {
            self.state = HelloHandshakeState::QuerySent;
        }
        let mut body = json!({
            "q": "hello",
            "v": [TSP_VERSION],
            "app": self.app_name,
            "features": self.advertised_features,
            "apc": self.limits.max_apc_body_bytes,
            "credits": TSP_DEFAULT_CREDITS,
        });
        if let (Some(ver), Some(obj)) = (&self.app_version, body.as_object_mut()) {
            obj.insert("ver".to_owned(), Value::String(ver.clone()));
        }
        TspFrame::new(TspVerb::Hello, body)
    }

    /// Encode the outbound `hello` query directly as a bounded APC string.
    pub fn encode_query_apc(&mut self) -> Result<String, TspLiveError> {
        let frame = self.build_query_frame();
        let encoded = encode_tsp_frame_with_limit(&frame, self.limits.max_apc_body_bytes)?;
        Ok(encoded)
    }

    /// Enter optimistic `Assumed` mode for terminals known to speak TSP v1 before their reply lands.
    pub fn assume_optimistic(&mut self, columns: u16, dark: bool) {
        self.state = HelloHandshakeState::Assumed;
        self.negotiated = Some(TspHelloCapabilities {
            protocol_version: TSP_VERSION,
            terminal_name: "tern".to_owned(),
            supported_kinds: vec![
                "box".to_owned(),
                "text".to_owned(),
                "markdown".to_owned(),
                "image".to_owned(),
                "overlay".to_owned(),
            ],
            features: vec!["blobs".to_owned()],
            apc_limit: self.limits.max_apc_body_bytes.min(TSP_DEFAULT_APC_LIMIT),
            credits: TSP_DEFAULT_CREDITS,
            columns: columns.max(1),
            dark,
            reduce_motion: false,
        });
    }

    /// Validate and apply an inbound `hello` reply frame, sanitizing all strings and clamping caps.
    pub fn apply_reply_frame(
        &mut self,
        frame: &TspFrame,
    ) -> Result<TspHelloCapabilities, TspLiveError> {
        if frame.verb != TspVerb::Hello {
            return Err(TspLiveError::InvalidHandshake(format!(
                "expected hello verb, received `{}`",
                frame.verb.as_wire()
            )));
        }

        let Some(obj) = frame.body.as_object() else {
            return Err(TspLiveError::InvalidHandshake(
                "hello reply body must be a JSON object".to_owned(),
            ));
        };

        if let Some(reply_tag) = obj.get("r").and_then(Value::as_str) {
            if reply_tag != "hello" {
                return Err(TspLiveError::InvalidHandshake(format!(
                    "unexpected hello reply tag `{}`",
                    sanitize_single_line(reply_tag)
                )));
            }
        }

        let peer_version = obj
            .get("v")
            .and_then(Value::as_u64)
            .and_then(|val| u32::try_from(val).ok())
            .ok_or_else(|| {
                TspLiveError::InvalidHandshake("missing numeric `v` protocol version".to_owned())
            })?;

        if peer_version != TSP_VERSION {
            self.state = HelloHandshakeState::Unsupported;
            self.negotiated = None;
            return Err(TspLiveError::UnsupportedProtocolVersion {
                peer_version,
                expected: TSP_VERSION,
            });
        }

        let terminal_name = obj
            .get("term")
            .and_then(Value::as_str)
            .map(sanitize_single_line)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "unknown".to_owned());

        let supported_kinds = extract_string_list(obj.get("kinds"));
        let features = extract_string_list(obj.get("features"));

        let requested_apc = obj
            .get("apc")
            .and_then(Value::as_u64)
            .and_then(|val| usize::try_from(val).ok())
            .filter(|&val| val > 0)
            .unwrap_or(TSP_DEFAULT_APC_LIMIT);
        let apc_limit = requested_apc.clamp(256, self.limits.max_apc_body_bytes);

        let requested_credits = obj
            .get("credits")
            .and_then(Value::as_u64)
            .and_then(|val| usize::try_from(val).ok())
            .filter(|&val| val > 0)
            .unwrap_or(TSP_DEFAULT_CREDITS);
        let credits = requested_credits.clamp(1, MAX_NEGOTIATED_CREDITS);

        let columns = obj
            .get("cols")
            .and_then(Value::as_u64)
            .and_then(|val| u16::try_from(val).ok())
            .filter(|&val| val > 0)
            .unwrap_or(80);

        let dark = obj.get("dark").and_then(Value::as_bool).unwrap_or(true);
        let reduce_motion = obj
            .get("reduceMotion")
            .or_else(|| obj.get("reduce_motion"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let caps = TspHelloCapabilities {
            protocol_version: peer_version,
            terminal_name,
            supported_kinds,
            features,
            apc_limit,
            credits,
            columns,
            dark,
            reduce_motion,
        };
        self.state = HelloHandshakeState::Confirmed;
        self.negotiated = Some(caps.clone());
        Ok(caps)
    }
}

fn extract_string_list(value: Option<&Value>) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let raw = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    sanitize_string_list(raw)
}

fn sanitize_string_list(items: Vec<String>) -> Vec<String> {
    let mut clean = Vec::with_capacity(items.len().min(MAX_HELLO_CAPABILITY_ITEMS));
    for item in items {
        if clean.len() >= MAX_HELLO_CAPABILITY_ITEMS {
            break;
        }
        let sanitized = sanitize_single_line(&item);
        if !sanitized.is_empty() && !clean.iter().any(|existing| existing == &sanitized) {
            clean.push(sanitized);
        }
    }
    clean
}
