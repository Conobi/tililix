//! The server half of `bi.cono.tililix.Tililix.Cli1`, exported on GApplication's
//! own connection at the application object path.
//!
//! Calls run on the GTK main thread. Every argument is untrusted: any
//! same-user peer can call, not only our client.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use glib::prelude::*;
use tililix_core::cli::request::{checked_title, CliError};
use tililix_core::cli::SpawnOpts;

use crate::application::Application;

/// The interface name. A protocol name: it does not follow `TILILIX_APP_ID`.
pub(crate) const INTERFACE: &str = concat!(tililix_core::app_id!(), ".Cli1");

/// Introspection data; GDBus rejects calls whose argument types do not match it.
const XML: &str = concat!(
    r#"<node>
  <interface name=""#,
    tililix_core::app_id!(),
    r#".Cli1">
    <method name="OpenWindow">
      <arg type="a{sv}" name="opts" direction="in"/>
      <arg type="u" name="pane" direction="out"/>
    </method>
    <method name="NewTab">
      <arg type="u" name="target" direction="in"/>
      <arg type="a{sv}" name="opts" direction="in"/>
      <arg type="u" name="pane" direction="out"/>
    </method>
    <method name="Split">
      <arg type="u" name="target" direction="in"/>
      <arg type="s" name="dir" direction="in"/>
      <arg type="a{sv}" name="opts" direction="in"/>
      <arg type="u" name="pane" direction="out"/>
    </method>
    <method name="Focus">
      <arg type="u" name="target" direction="in"/>
      <arg type="s" name="dir" direction="in"/>
      <arg type="a{sv}" name="opts" direction="in"/>
    </method>
    <method name="Close">
      <arg type="u" name="target" direction="in"/>
      <arg type="s" name="what" direction="in"/>
    </method>
    <method name="Maximize">
      <arg type="u" name="target" direction="in"/>
    </method>
    <method name="Rename">
      <arg type="u" name="target" direction="in"/>
      <arg type="a{sv}" name="opts" direction="in"/>
    </method>
    <method name="ListPanes">
      <arg type="s" name="json" direction="out"/>
    </method>
  </interface>
</node>"#
);

/// Exports `Cli1` for `app` at `object_path` on `connection`.
///
/// # Errors
///
/// The GLib error when the path already has this interface.
pub(crate) fn register(
    app: &Application,
    connection: &gio::DBusConnection,
    object_path: &str,
) -> Result<gio::RegistrationId, glib::Error> {
    let info = gio::DBusNodeInfo::for_xml(XML)?
        .lookup_interface(INTERFACE)
        .expect("the XML declares the interface");
    let app = app.downgrade();
    connection
        .register_object(object_path, &info)
        .method_call(move |_, _, _, _, method, params, invocation| {
            let result = match app.upgrade() {
                Some(app) => dispatch(&app, method, &params),
                None => Err(CliError::Refused("Tililix is shutting down".into())),
            };
            match result {
                Ok(reply) => invocation.return_value(Some(&reply)),
                Err(e) => invocation.return_dbus_error(&e.dbus_name(), &e.to_string()),
            }
        })
        .build()
}

/// Runs one method and builds its reply tuple. Pane target `0` means the
/// focused pane; before the first window exists only `OpenWindow` can succeed
/// (`Cli1` is exported in `startup`, before `activate` seeds the workspace).
fn dispatch(
    app: &Application,
    method: &str,
    params: &glib::Variant,
) -> Result<glib::Variant, CliError> {
    if method != "OpenWindow" && !app.is_seeded() {
        return Err(CliError::Refused("Tililix has no window yet".into()));
    }
    // GDBus checked the signature against `XML`, so the children exist.
    let target = || {
        params
            .child_value(0)
            .get::<u32>()
            .ok_or_else(|| CliError::InvalidArgs("the target must be a u32".into()))
    };
    let word = |i: usize| {
        params
            .child_value(i)
            .str()
            .map(str::to_owned)
            .ok_or_else(|| CliError::InvalidArgs("expected a string".into()))
    };
    let done = || ().to_variant();
    match method {
        "OpenWindow" => {
            let (opts, caller_cwd) = decode_opts(&params.child_value(0), true)?;
            let request = crate::cli_ops::prepare(app, &opts, caller_cwd.as_deref(), None)?;
            let pane = crate::cli_ops::open_window(app, Some(request));
            // A remote call that opens the process's first window never shows the setup.
            crate::first_run::on_first_window(app, crate::first_run::LaunchKind::Remote);
            Ok((crate::cli_ops::number_of(app, pane)?,).to_variant())
        }
        "NewTab" => {
            let (opts, caller_cwd) = decode_opts(&params.child_value(1), true)?;
            let pane = crate::cli_ops::new_tab(app, target()?, &opts, caller_cwd.as_deref())?;
            Ok((pane,).to_variant())
        }
        "Split" => {
            let (opts, caller_cwd) = decode_opts(&params.child_value(2), false)?;
            let pane =
                crate::cli_ops::split(app, target()?, &word(1)?, &opts, caller_cwd.as_deref())?;
            Ok((pane,).to_variant())
        }
        "Focus" => {
            let dir = word(1)?;
            match decode_focus_opts(&params.child_value(2))? {
                None => crate::cli_ops::focus(app, target()?, &dir),
                Some(_) if dir != "self" => Err(CliError::InvalidArgs(
                    "a tab and a direction cannot be combined".into(),
                )),
                Some(tab) => crate::cli_ops::focus_tab(app, target()?, tab),
            }
            .map(|()| done())
        }
        "Close" => crate::cli_ops::close(app, target()?, &word(1)?).map(|()| done()),
        "Maximize" => crate::cli_ops::maximize(app, target()?).map(|()| done()),
        "Rename" => {
            let (tab, title) = decode_rename_opts(&params.child_value(1))?;
            crate::cli_ops::rename(app, target()?, tab, title).map(|()| done())
        }
        "ListPanes" => {
            let json = serde_json::to_string(&crate::cli_ops::list_panes(app))
                .map_err(|e| CliError::Refused(e.to_string()))?;
            Ok((json,).to_variant())
        }
        other => Err(CliError::InvalidArgs(format!("unknown method {other}"))),
    }
}

/// Decodes an `a{sv}` options dict: `argv` (`aay`), `cwd` and `caller_cwd`
/// (`ay`), `profile` and `title` (`s`; `title` only when `allow_title`).
/// Any other key or type is `InvalidArgs`. Returns the options and the
/// caller's cwd.
pub(crate) fn decode_opts(
    dict: &glib::Variant,
    allow_title: bool,
) -> Result<(SpawnOpts, Option<PathBuf>), CliError> {
    let mut opts = SpawnOpts::default();
    let mut caller_cwd = None;
    for entry in dict.iter() {
        let key = entry.child_value(0).str().unwrap_or_default().to_owned();
        let value = entry
            .child_value(1)
            .as_variant()
            .ok_or_else(|| CliError::InvalidArgs(format!("option '{key}' is not a variant")))?;
        match (key.as_str(), value.type_().as_str()) {
            ("argv", "aay") => {
                opts.argv = Some(
                    value
                        .iter()
                        .map(|arg| bytes(&arg))
                        .collect::<Result<_, _>>()?,
                )
            }
            ("cwd", "ay") => opts.cwd = Some(PathBuf::from(bytes(&value)?)),
            ("caller_cwd", "ay") => caller_cwd = Some(PathBuf::from(bytes(&value)?)),
            ("profile", "s") => opts.profile = value.str().map(str::to_owned),
            ("title", "s") if allow_title => opts.title = value.str().map(str::to_owned),
            (key, ty) => {
                return Err(CliError::InvalidArgs(format!(
                    "unexpected option '{key}' of type {ty}"
                )))
            }
        }
    }
    Ok((opts, caller_cwd))
}

/// Decodes `Focus`'s `a{sv}` options: only `tab` (`u`, 1 or more), the
/// 1-based position of a tab in the target's window.
pub(crate) fn decode_focus_opts(dict: &glib::Variant) -> Result<Option<u32>, CliError> {
    let mut tab = None;
    for entry in dict.iter() {
        let key = entry.child_value(0).str().unwrap_or_default().to_owned();
        let value = entry
            .child_value(1)
            .as_variant()
            .ok_or_else(|| CliError::InvalidArgs(format!("option '{key}' is not a variant")))?;
        match (key.as_str(), value.get::<u32>()) {
            ("tab", Some(0)) => return Err(CliError::InvalidArgs("tab numbers start at 1".into())),
            ("tab", Some(n)) => tab = Some(n),
            (key, _) => {
                return Err(CliError::InvalidArgs(format!(
                    "unexpected option '{key}' of type {}",
                    value.type_()
                )))
            }
        }
    }
    Ok(tab)
}

/// Decodes `Rename`'s `a{sv}` options: `tab` (`u`, 1 or more) picks a tab of
/// the target's window instead of the target's own; `title` (`s`) is checked
/// again against the tab title rules, and a missing or blank one clears.
pub(crate) fn decode_rename_opts(
    dict: &glib::Variant,
) -> Result<(Option<u32>, Option<String>), CliError> {
    let mut tab = None;
    let mut title = None;
    for entry in dict.iter() {
        let key = entry.child_value(0).str().unwrap_or_default().to_owned();
        let value = entry
            .child_value(1)
            .as_variant()
            .ok_or_else(|| CliError::InvalidArgs(format!("option '{key}' is not a variant")))?;
        match (key.as_str(), value.type_().as_str()) {
            ("tab", "u") => match value.get::<u32>() {
                Some(0) | None => {
                    return Err(CliError::InvalidArgs("tab numbers start at 1".into()))
                }
                n => tab = n,
            },
            ("title", "s") => title = checked_title(value.str().unwrap_or_default())?,
            (key, ty) => {
                return Err(CliError::InvalidArgs(format!(
                    "unexpected option '{key}' of type {ty}"
                )))
            }
        }
    }
    Ok((tab, title))
}

/// Decodes an `ay` byte string: one trailing NUL (GLib's bytestring
/// convention) is dropped, any other NUL is refused.
fn bytes(value: &glib::Variant) -> Result<OsString, CliError> {
    let raw = value
        .fixed_array::<u8>()
        .map_err(|_| CliError::InvalidArgs("expected a byte string".into()))?;
    let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
    if raw.contains(&0) {
        return Err(CliError::InvalidArgs(
            "NUL byte inside a byte string".into(),
        ));
    }
    Ok(OsString::from_vec(raw.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use std::path::Path;

    #[test]
    fn opts_round_trip_through_the_wire_format() {
        let opts = SpawnOpts {
            argv: Some(vec![
                OsString::from("vim"),
                OsString::from_vec(vec![b'f', 0xff]),
            ]),
            cwd: Some(PathBuf::from("/tmp")),
            profile: Some("Ops".into()),
            title: Some("logs".into()),
        };
        let wire = crate::cli_client::encode_opts(&opts, Some(Path::new("/home")));
        let (back, caller) = decode_opts(&wire, true).expect("decodes");
        assert_eq!(back, opts);
        assert_eq!(caller.as_deref(), Some(Path::new("/home")));
    }

    #[test]
    fn a_launcher_open_keeps_command_directory_and_title_over_the_wire() {
        let mut opts = SpawnOpts {
            argv: Some(vec![OsString::from("ls"), OsString::from("-la")]),
            cwd: Some(PathBuf::from("relative/dir")),
            title: Some("T".into()),
            ..SpawnOpts::default()
        };
        let here = crate::cli_client::absolutize(&mut opts)
            .expect("the test directory exists")
            .expect("tests run in a directory");
        let wire = crate::cli_client::encode_opts(&opts, Some(here.as_path()));
        let (back, caller) = decode_opts(&wire, true).expect("OpenWindow takes a title");
        assert_eq!(back.cwd, Some(here.join("relative/dir")));
        assert_eq!(back.title.as_deref(), Some("T"));
        assert_eq!(
            back.argv,
            Some(vec![OsString::from("ls"), OsString::from("-la")])
        );
        assert_eq!(back.profile, None);
        assert_eq!(caller, Some(here));
    }

    #[test]
    fn a_title_where_none_applies_is_invalid() {
        let opts = SpawnOpts {
            title: Some("x".into()),
            ..SpawnOpts::default()
        };
        let wire = crate::cli_client::encode_opts(&opts, None);
        assert!(matches!(
            decode_opts(&wire, false),
            Err(CliError::InvalidArgs(_))
        ));
    }

    #[test]
    fn unknown_keys_wrong_types_and_interior_nul_are_invalid() {
        let dict = glib::VariantDict::new(None);
        dict.insert_value("env", &"x".to_variant());
        assert!(matches!(
            decode_opts(&dict.end(), true),
            Err(CliError::InvalidArgs(_))
        ));

        let dict = glib::VariantDict::new(None);
        dict.insert_value("cwd", &"/tmp".to_variant());
        assert!(
            matches!(
                decode_opts(&dict.end(), true),
                Err(CliError::InvalidArgs(_))
            ),
            "cwd must be ay"
        );

        let dict = glib::VariantDict::new(None);
        let nul = glib::Variant::array_from_fixed_array(b"a\0b\0".as_slice());
        dict.insert_value(
            "argv",
            &glib::Variant::array_from_iter_with_type(glib::VariantTy::BYTE_STRING, [nul]),
        );
        assert!(matches!(
            decode_opts(&dict.end(), true),
            Err(CliError::InvalidArgs(_))
        ));
    }

    #[test]
    fn focus_opts_take_only_a_positive_u32_tab() {
        let dict = |key: &str, value: glib::Variant| {
            let dict = glib::VariantDict::new(None);
            dict.insert_value(key, &value);
            decode_focus_opts(&dict.end())
        };
        assert_eq!(
            decode_focus_opts(&glib::VariantDict::new(None).end()),
            Ok(None)
        );
        assert_eq!(dict("tab", 2u32.to_variant()), Ok(Some(2)));
        for (key, value) in [
            ("tab", 0u32.to_variant()),
            ("tab", 2i32.to_variant()),
            ("tab", "2".to_variant()),
            ("tab", 2u64.to_variant()),
            ("window", 1u32.to_variant()),
        ] {
            assert!(
                matches!(dict(key, value.clone()), Err(CliError::InvalidArgs(_))),
                "{key} = {value}"
            );
        }
        let encoded = crate::cli_client::encode_focus_opts(Some(3));
        assert_eq!(decode_focus_opts(&encoded), Ok(Some(3)));
        let encoded = crate::cli_client::encode_focus_opts(None);
        assert_eq!(decode_focus_opts(&encoded), Ok(None));
    }

    #[test]
    fn rename_opts_take_a_positive_tab_and_a_checked_title() {
        let decode = |pairs: &[(&str, glib::Variant)]| {
            let dict = glib::VariantDict::new(None);
            for (key, value) in pairs {
                dict.insert_value(key, value);
            }
            decode_rename_opts(&dict.end())
        };
        assert_eq!(decode(&[]), Ok((None, None)));
        assert_eq!(
            decode(&[("tab", 2u32.to_variant()), ("title", " logs ".to_variant())]),
            Ok((Some(2), Some("logs".into())))
        );
        assert_eq!(decode(&[("title", "  ".to_variant())]), Ok((None, None)));
        for (key, value) in [
            ("tab", 0u32.to_variant()),
            ("tab", 2i32.to_variant()),
            ("title", "a\x1bb".to_variant()),
            ("title", "a".repeat(129).to_variant()),
            ("title", 1u32.to_variant()),
            ("pane", 1u32.to_variant()),
        ] {
            assert!(
                matches!(
                    decode(&[(key, value.clone())]),
                    Err(CliError::InvalidArgs(_))
                ),
                "{key} = {value}"
            );
        }
        let encoded = crate::cli_client::encode_rename_opts(Some(3), Some("x"));
        assert_eq!(
            decode_rename_opts(&encoded),
            Ok((Some(3), Some("x".into())))
        );
        let encoded = crate::cli_client::encode_rename_opts(None, None);
        assert_eq!(decode_rename_opts(&encoded), Ok((None, None)));
    }

    #[test]
    fn object_path_follows_gapplication() {
        assert_eq!(
            crate::cli_client::object_path("bi.cono.tililix.Tililix.Test-1"),
            "/bi/cono/tililix/Tililix/Test_1"
        );
    }

    /// Shader paths never travel over D-Bus: the interface's methods are
    /// pinned, none names a shader, and the options dict refuses shader keys.
    #[test]
    fn cli1_methods_are_pinned() {
        gio::DBusNodeInfo::for_xml(XML).expect("valid introspection data");
        let methods: Vec<&str> = XML
            .split("<method name=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        assert_eq!(
            methods,
            [
                "OpenWindow",
                "NewTab",
                "Split",
                "Focus",
                "Close",
                "Maximize",
                "Rename",
                "ListPanes"
            ]
        );
        assert!(!XML.to_ascii_lowercase().contains("shader"));
        for key in ["shader", "custom_shaders", "custom-shader"] {
            let dict = glib::VariantDict::new(None);
            dict.insert_value(key, &"a.glsl".to_variant());
            assert!(
                matches!(
                    decode_opts(&dict.end(), true),
                    Err(CliError::InvalidArgs(_))
                ),
                "{key}"
            );
        }
    }
}
