//! What the computer can draw with: whether a window gets an OpenGL a GUI can use.
//!
//! Windows always has an OpenGL, but without a graphics driver (Windows Server, virtual machines, remote sessions)
//! it is "GDI Generic" 1.1 from 1997, drawn by the CPU and too old for a modern GUI.

use std::fmt;

/// The OpenGL a window of this session gets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpenGl {
    /// `GL_VERSION`, e.g. "4.6.0 NVIDIA 566.03" or "1.1.0".
    pub version: String,
    /// `GL_RENDERER`, e.g. "GDI Generic".
    pub renderer: String,
    /// `GL_VENDOR`.
    pub vendor: String,
    /// Why it could not be asked.
    pub error: Option<String>,
}

impl OpenGl {
    /// The leading "major.minor" of the version.
    fn major(&self) -> Option<u32> {
        self.version.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    }

    /// A GUI can draw with it: OpenGL 2 or newer from a real driver (not the software OpenGL 1.1 of Windows).
    pub fn usable(&self) -> bool {
        self.error.is_none() && self.major().is_some_and(|major| major >= 2) && self.renderer != "GDI Generic"
    }
}

impl fmt::Display for OpenGl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.error {
            Some(error) => write!(f, "none ({error})"),
            None => write!(f, "{} ({}, {})", self.version, self.renderer, self.vendor),
        }
    }
}

/// Asks the system. Outside Windows the answer is "usable" without a test: there the window toolkit reports a
/// missing OpenGL itself.
pub fn opengl() -> OpenGl {
    #[cfg(windows)]
    {
        match crate::win::opengl::probe() {
            Ok((version, renderer, vendor)) => OpenGl { version, renderer, vendor, error: None },
            Err(error) => OpenGl { error: Some(error), ..OpenGl::default() },
        }
    }
    #[cfg(not(windows))]
    OpenGl { version: "2.0 (not tested)".into(), renderer: "unknown".into(), vendor: "unknown".into(), error: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gl(version: &str, renderer: &str) -> OpenGl {
        OpenGl { version: version.into(), renderer: renderer.into(), ..OpenGl::default() }
    }

    #[test]
    fn the_software_opengl_of_windows_is_not_usable() {
        assert!(gl("4.6.0 NVIDIA 566.03", "NVIDIA GeForce RTX 4070/PCIe/SSE2").usable());
        assert!(gl("2.1 Mesa 23.0", "llvmpipe").usable());
        // Windows Server without a graphics driver, a remote session.
        assert!(!gl("1.1.0", "GDI Generic").usable());
        assert!(!gl("1.4", "Old card").usable());
        assert!(!gl("", "").usable());
        assert!(!OpenGl { error: Some("no OpenGL context".into()), ..gl("4.6", "x") }.usable());
    }

    #[test]
    fn this_computer_answers() {
        // Whatever the answer is, asking must not fail or hang.
        let opengl = opengl();
        assert!(!opengl.to_string().is_empty());
    }
}
