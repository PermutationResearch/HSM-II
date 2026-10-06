//! Stable-prefix context caching with TTL and content-hash invalidation.
//!
//! Marks a leading slice of the conversation with `cache_control: "ephemeral"` so that a
//! `Transport` which forwards that field to a compatible backend (e.g. Anthropic prompt
//! caching) can reuse the KV computation across turns. As of this writing, neither
//! `DirectTransport` nor `ProxyTransport` reads `Message.cache_control`, so the marking
//! computed here has no effect on outgoing requests until a transport forwards it.
//! The cache is invalidated when the prefix content changes or the TTL expires.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use super::{Message, Role};

/// Anthropic's prompt cache TTL is 5 minutes; stay 30 s inside to avoid stale reads.
pub const DEFAULT_TTL: Duration = Duration::from_secs(270);

/// Tracks the stable prefix of a conversation and marks messages for provider caching.
pub struct ContextCache {
    prefix_hash: Option<u64>,
    /// Number of messages in the currently cached prefix (exclusive upper bound).
    prefix_len: usize,
    expires_at: Option<Instant>,
    pub ttl: Duration,
    /// Non-system user/assistant turn-pairs to include beyond leading system messages.
    /// Each "turn" contributes up to 2 messages (user + assistant).
    pub stable_turns: usize,
}

impl Default for ContextCache {
    fn default() -> Self {
        Self {
            prefix_hash: None,
            prefix_len: 0,
            expires_at: None,
            ttl: DEFAULT_TTL,
            stable_turns: 0,
        }
    }
}

impl ContextCache {
    pub fn new(stable_turns: usize) -> Self {
        Self {
            stable_turns,
            ..Default::default()
        }
    }

    pub fn is_valid(&self) -> bool {
        self.expires_at.map(|e| Instant::now() < e).unwrap_or(false)
    }

    pub fn invalidate(&mut self) {
        self.prefix_hash = None;
        self.prefix_len = 0;
        self.expires_at = None;
    }

    /// Return a new message list with `cache_control` set on the stable prefix.
    /// The last message is never included in the prefix (the LLM must see it as new input).
    pub fn apply(&mut self, messages: &[Message]) -> Vec<Message> {
        if messages.is_empty() {
            return Vec::new();
        }

        // Leading system messages + first stable_turns*2 non-system messages,
        // but never include the final message.
        let sys_end = messages
            .iter()
            .take_while(|m| matches!(m.role, Role::System))
            .count();
        let prefix_end = (sys_end + self.stable_turns * 2).min(messages.len().saturating_sub(1));

        if prefix_end == 0 {
            return messages.to_vec();
        }

        let hash = hash_messages(&messages[..prefix_end]);

        // Re-anchor when content changed or TTL expired
        if self.prefix_hash != Some(hash) || !self.is_valid() {
            self.prefix_hash = Some(hash);
            self.prefix_len = prefix_end;
            self.expires_at = Some(Instant::now() + self.ttl);
        }

        messages
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if i < self.prefix_len {
                    let mut msg = m.clone();
                    msg.cache_control = Some("ephemeral".to_string());
                    msg
                } else {
                    m.clone()
                }
            })
            .collect()
    }
}

fn hash_messages(messages: &[Message]) -> u64 {
    let mut h = DefaultHasher::new();
    for m in messages {
        format!("{:?}", m.role).hash(&mut h);
        m.content.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_core::now;

    fn make_msg(role: Role, content: &str) -> Message {
        Message {
            role,
            content: content.to_string(),
            tool_calls: None,
            tool_call_id: None,
            attachments: Vec::new(),
            timestamp: now(),
            cache_control: None,
        }
    }

    #[test]
    fn marks_stable_prefix() {
        let mut cache = ContextCache::new(1);
        let msgs = vec![
            make_msg(Role::System, "system"),
            make_msg(Role::User, "hi"),
            make_msg(Role::Assistant, "hello"),
            make_msg(Role::User, "new question"),
        ];
        let out = cache.apply(&msgs);
        // system + 2 non-system = 3, but last message excluded
        // prefix_end = min(1 + 1*2, 4-1) = min(3, 3) = 3
        assert_eq!(out[0].cache_control, Some("ephemeral".to_string()));
        assert_eq!(out[1].cache_control, Some("ephemeral".to_string()));
        assert_eq!(out[2].cache_control, Some("ephemeral".to_string()));
        assert_eq!(out[3].cache_control, None); // last message untouched
    }

    #[test]
    fn invalidates_on_content_change() {
        let mut cache = ContextCache::new(0); // system only
        let msgs1 = vec![
            make_msg(Role::System, "system v1"),
            make_msg(Role::User, "hi"),
        ];
        let _ = cache.apply(&msgs1);
        assert!(cache.prefix_hash.is_some());

        let msgs2 = vec![
            make_msg(Role::System, "system v2"), // changed
            make_msg(Role::User, "hi"),
        ];
        let h_before = cache.prefix_hash;
        let _ = cache.apply(&msgs2);
        assert_ne!(cache.prefix_hash, h_before);
    }

    #[test]
    fn never_marks_single_message() {
        let mut cache = ContextCache::new(2);
        let msgs = vec![make_msg(Role::User, "only message")];
        let out = cache.apply(&msgs);
        assert_eq!(out[0].cache_control, None);
    }
}
