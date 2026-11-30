//! References to profiles as stored in the settings: `trebuchet://<mods|sync|clients|servers>/<escaped name>`, a
//! client connection as `trebuchet://<sync|clients>/<name>/<connection>`, or a legacy plain name (port of
//! `ClientProfileRef.cs`, `ServerProfileRef.cs`, `ModListProfileRef.cs`, `SyncProfileRef.cs`, `IPRef.cs` and the
//! parsing in `Services/AppFilesEx.cs`).

use crate::dotnet::uri::{AbsoluteUri, escape_data_string, parse_absolute, unescape_data_string};
use std::fmt;
use trebuchet_core::constants::{
    FOLDER_CLIENT_PROFILES, FOLDER_MODLIST_PROFILES, FOLDER_SERVER_PROFILES, FOLDER_SYNC_PROFILES, URI_CLIENT_HOST,
    URI_MOD_LIST_HOST, URI_SCHEME, URI_SERVER_HOST, URI_SYNC_HOST,
};

/// The four kinds of profiles and how they are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileKind {
    /// Client saves: a folder per save with `profile.json` (the folder is the game `Saved` folder).
    Client,
    /// Server saves: a folder per save with `profile.json` (the folder is the server `Saved` folder).
    Server,
    /// Mod lists: `<name>.json`.
    ModList,
    /// Sync lists: `<name>.json`.
    Sync,
}

impl ProfileKind {
    /// Every kind.
    pub const ALL: [ProfileKind; 4] =
        [ProfileKind::Client, ProfileKind::Server, ProfileKind::ModList, ProfileKind::Sync];

    /// Host of the reference URI (`Constants.Uri*Host`).
    pub fn uri_host(self) -> &'static str {
        match self {
            ProfileKind::Client => URI_CLIENT_HOST,
            ProfileKind::Server => URI_SERVER_HOST,
            ProfileKind::ModList => URI_MOD_LIST_HOST,
            ProfileKind::Sync => URI_SYNC_HOST,
        }
    }

    /// The kind of a URI host (`AppFilesEx.GetFileHandler`).
    pub fn from_uri_host(host: &str) -> Option<ProfileKind> {
        ProfileKind::ALL.into_iter().find(|kind| kind.uri_host() == host)
    }

    /// Folder of the profiles below `<profile root>/<edition>`.
    pub fn folder_name(self) -> &'static str {
        match self {
            ProfileKind::Client => FOLDER_CLIENT_PROFILES,
            ProfileKind::Server => FOLDER_SERVER_PROFILES,
            ProfileKind::ModList => FOLDER_MODLIST_PROFILES,
            ProfileKind::Sync => FOLDER_SYNC_PROFILES,
        }
    }

    /// `IAppFileHandler.UseSubFolders`: a folder per profile (client and server saves) instead of a file.
    pub fn uses_sub_folders(self) -> bool {
        matches!(self, ProfileKind::Client | ProfileKind::Server)
    }

    /// Can be the mod list of the client or an instance (`IPRefWithModList`: mod lists and sync lists).
    pub fn has_mod_list(self) -> bool {
        matches!(self, ProfileKind::ModList | ProfileKind::Sync)
    }

    /// Has client connections (`IPRefWithClientConnection`: client saves and sync lists).
    pub fn has_client_connections(self) -> bool {
        matches!(self, ProfileKind::Client | ProfileKind::Sync)
    }
}

/// A profile of a kind, by name (`ClientProfileRef`, `ServerProfileRef`, `ModListProfileRef`, `SyncProfileRef`).
/// Equal when kind and name are equal (case sensitive, as the C# `Equals`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProfileRef {
    /// The kind.
    pub kind: ProfileKind,
    /// The name (folder name, or file name without `.json`).
    pub name: String,
}

impl ProfileRef {
    /// A reference.
    pub fn new(kind: ProfileKind, name: impl Into<String>) -> Self {
        ProfileRef { kind, name: name.into() }
    }

    /// `Uri.OriginalString` of the reference, as stored in the settings: `trebuchet://<host>/<Uri.EscapeDataString(name)>`.
    pub fn uri(&self) -> String {
        format!("{URI_SCHEME}://{}/{}", self.kind.uri_host(), escape_data_string(&self.name))
    }

    /// Port of `AppFilesEx.TryParse<T, TRef>(string)`: a URI whose host is the one of a kind and that has a name.
    /// The scheme is not checked, like in C#.
    pub fn parse_uri(text: &str) -> Option<ProfileRef> {
        let uri = parse_absolute(text)?;
        let kind = ProfileKind::from_uri_host(&uri.host)?;
        Some(ProfileRef::new(kind, first_segment(&uri)?))
    }
}

impl fmt::Display for ProfileRef {
    /// The name (`ToString()` of the references).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// `Uri.UnescapeDataString(uri.Segments[1])`, `None` when the URI has no segment.
///
/// C# keeps the `/` that ends a segment followed by another one (`trebuchet://sync/Name/Conn` gave `Name/`); here the
/// segment is the name alone, so connection references find their profile.
fn first_segment(uri: &AbsoluteUri) -> Option<String> {
    uri.segments.first().map(|segment| unescape_data_string(segment))
}

/// A `trebuchet:` URI with one of the given kinds (`TryParseModListRef`, `TryParseConnectionRef`).
fn parse_with_kinds(text: &str, kinds: &[ProfileKind]) -> Option<ProfileRef> {
    let uri = parse_absolute(text)?;
    if uri.scheme != URI_SCHEME {
        return None;
    }
    let kind = ProfileKind::from_uri_host(&uri.host).filter(|kind| kinds.contains(kind))?;
    Some(ProfileRef::new(kind, first_segment(&uri)?))
}

/// Port of `AppFilesEx.TryParseModListRef(string)`: a `trebuchet://mods/...` or `trebuchet://sync/...` reference.
pub fn parse_mod_list_ref(text: &str) -> Option<ProfileRef> {
    parse_with_kinds(text, &[ProfileKind::Sync, ProfileKind::ModList])
}

/// Port of `AppFilesEx.TryParseConnectionRef(string)`: a `trebuchet://sync/...` or `trebuchet://clients/...`
/// reference (the source of client connections).
pub fn parse_connection_ref(text: &str) -> Option<ProfileRef> {
    parse_with_kinds(text, &[ProfileKind::Sync, ProfileKind::Client])
}

/// Port of `AppFilesEx.ResolveClientConnectionRef`: `trebuchet://<sync|clients>/<profile>/<connection>` gives the
/// source profile and the name of the connection. The scheme is not checked, like in C#.
pub fn parse_client_connection_ref(text: &str) -> Option<(ProfileRef, String)> {
    let uri = parse_absolute(text)?;
    if uri.segments.len() < 2 {
        return None;
    }
    let kind = ProfileKind::from_uri_host(&uri.host).filter(|kind| kind.has_client_connections())?;
    Some((ProfileRef::new(kind, unescape_data_string(&uri.segments[0])), unescape_data_string(&uri.segments[1])))
}

/// The URI of a client connection: `trebuchet://<sync|clients>/<profile>/<connection>`.
pub fn connection_uri(source: &ProfileRef, connection: &str) -> String {
    format!("{}/{}", source.uri(), escape_data_string(connection))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris() {
        let reference = ProfileRef::new(ProfileKind::ModList, "My List (2)");
        assert_eq!(reference.uri(), "trebuchet://mods/My%20List%20%282%29");
        assert_eq!(ProfileRef::parse_uri(&reference.uri()), Some(reference.clone()));
        assert_eq!(ProfileRef::new(ProfileKind::Client, "Exiles 3.0").uri(), "trebuchet://clients/Exiles%203.0");
        assert_eq!(ProfileRef::new(ProfileKind::Server, "a").uri(), "trebuchet://servers/a");
        assert_eq!(ProfileRef::new(ProfileKind::Sync, "a").uri(), "trebuchet://sync/a");
        assert_eq!(ProfileRef::parse_uri("Default"), None, "a legacy plain name is no URI");
        assert_eq!(ProfileRef::parse_uri("trebuchet://mods"), None);
        assert_eq!(ProfileRef::parse_uri("trebuchet://other/x"), None);
        assert_eq!(reference.to_string(), "My List (2)");
    }

    #[test]
    fn mod_list_and_connection_refs() {
        assert_eq!(parse_mod_list_ref("trebuchet://sync/S"), Some(ProfileRef::new(ProfileKind::Sync, "S")));
        assert_eq!(parse_mod_list_ref("trebuchet://mods/M"), Some(ProfileRef::new(ProfileKind::ModList, "M")));
        assert_eq!(parse_mod_list_ref("trebuchet://clients/C"), None);
        assert_eq!(parse_mod_list_ref("http://mods/M"), None);
        assert_eq!(parse_connection_ref("trebuchet://clients/C"), Some(ProfileRef::new(ProfileKind::Client, "C")));
        assert_eq!(parse_connection_ref("trebuchet://mods/M"), None);
        let source = ProfileRef::new(ProfileKind::Sync, "My Sync");
        let uri = connection_uri(&source, "Home Server");
        assert_eq!(uri, "trebuchet://sync/My%20Sync/Home%20Server");
        assert_eq!(parse_client_connection_ref(&uri), Some((source, "Home Server".to_string())));
        assert_eq!(parse_client_connection_ref("trebuchet://sync/OnlyProfile"), None);
        assert_eq!(parse_client_connection_ref("trebuchet://servers/a/b"), None);
    }
}
