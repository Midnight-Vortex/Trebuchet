//! The Mod API (port of `TrebuchetLib/ModApi` of the branch `ModAPI`): Trebuchet sends the mod list, the mod versions
//! and the state of one server instance to a small PHP API on a web server (`ModAPI/` of that branch), where the
//! players' launchers (Slingshot) read it.
//!
//! | C# | Rust |
//! |----|------|
//! | `ModApiRules` | [`rules`] |
//! | `ModApiConfig` | [`config`] |
//! | `ModApiKeyStore`, `ModApiDpapiProtector` | [`key_store`] |
//! | `ModApiPayload`, `ModApiPayloadBuilder` | [`payload`] |
//! | `ModApiPublisher`, `IModApiSource` | [`publisher`] |
//! | `LauncherModApiSource` | [`source`] |

pub mod config;
pub mod key_store;
pub mod payload;
pub mod publisher;
pub mod rules;
pub mod source;

pub use config::ModApiConfig;
pub use key_store::{KeyProtector, ModApiKeyStore};
pub use payload::{ModApiPayload, ModApiServerInfo};
pub use publisher::{
    HttpTransport, ModApiPublisher, ModApiPushOutcome, ModApiPushResult, ModApiSource, ModApiTiming, ModApiTransport,
    TransportError,
};
pub use source::ConfigSource;
