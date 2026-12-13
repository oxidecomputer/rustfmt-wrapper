// Copyright 2022 Oxide Computer Company

//! Use `rustfmt` to format generated code:
//! ```
//! let codegen = quote::quote!{ struct Foo { bar: String } };
//! let formatted: String = rustfmt_wrapper::rustfmt(codegen).unwrap();
//! ```

use std::{
    env,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

use thiserror::Error;

pub mod config;

#[derive(Error, Debug)]
#[non_exhaustive]
pub enum Error {
    /// Command `rustfmt` could not be found
    #[error("rustfmt is not installed")]
    NoRustfmt,
    /// Command `rustfmt` produced an error at runtime.
    #[error("rustfmt runtime error")]
    Rustfmt(String),
    /// Nightly channel required, but not found.
    #[error("nightly channel required for unstable options")]
    Unstable(String),
    /// Error with file IO
    #[error(transparent)]
    IO(#[from] std::io::Error),
    /// Error from reading stdin of rustfmt
    #[error(transparent)]
    Conversion(#[from] std::string::FromUtf8Error),
    /// Command `rustup` could not find `rustfmt` for the given toolchain.
    #[error("rustfmt not found for toolchain: {0}")]
    NoToolchain(String),
}

enum ToolchainFilter {
    Nightly,
    Any,
}

/// Use the `rustfmt` command to format the input.
pub fn rustfmt<T: ToString>(input: T) -> Result<String, Error> {
    // The only rustfmt default we override is edition = 2021 (vs 2015)
    let config = config::Config {
        edition: Some(config::Edition::Edition2021),
        ..Default::default()
    };
    rustfmt_config(config, input)
}

/// Use the `rustfmt` command to format the input with the given [`Config`].
///
/// [`Config`]: config::Config
pub fn rustfmt_config<T: ToString>(config: config::Config, input: T) -> Result<String, Error> {
    let rustfmt = if config.unstable() {
        which_rustfmt(ToolchainFilter::Nightly).ok_or(Error::Unstable(config.list_unstable()))?
    } else {
        which_rustfmt(ToolchainFilter::Any).ok_or(Error::NoRustfmt)?
    };
    format_with(rustfmt, config, input)
}

/// Use the `rustfmt` from the given `rustup` toolchain to format the input
/// with the given [`Config`].
///
/// The toolchain is any name `rustup` accepts, such as `nightly-2026-11-01`,
/// and must already be installed. This ignores the `RUSTFMT` environment
/// variable.
///
/// [`Config`]: config::Config
pub fn rustfmt_toolchain<T: ToString>(
    toolchain: &str,
    config: config::Config,
    input: T,
) -> Result<String, Error> {
    let output = Command::new("rustup")
        .args(["which", "--toolchain", toolchain, "rustfmt"])
        .env("RUSTUP_AUTO_INSTALL", "0")
        .output()?;
    if !output.status.success() {
        let err_str = String::from_utf8(output.stderr)?;
        return Err(Error::NoToolchain(err_str.trim().to_string()));
    }
    let rustfmt = PathBuf::from(String::from_utf8(output.stdout)?.trim());
    format_with(rustfmt, config, input)
}

fn format_with<T: ToString>(
    rustfmt: PathBuf,
    mut config: config::Config,
    input: T,
) -> Result<String, Error> {
    let input = input.to_string();

    // rustfmt's default edition is 2015; our default is 2021.
    if config.edition.is_none() {
        config.edition = Some(config::Edition::Edition2021);
    }

    let mut builder = tempfile::Builder::new();
    builder.prefix("rustfmt-wrapper");
    let outdir = builder.tempdir().expect("failed to create tmp file");

    let rustfmt_config_path = outdir.as_ref().join("rustfmt.toml");
    std::fs::write(
        rustfmt_config_path,
        toml::to_string_pretty(&config).unwrap(),
    )?;

    let mut args = vec![format!("--config-path={}", outdir.path().to_str().unwrap())];
    if config.unstable() {
        args.push("--unstable-features".to_string())
    }

    let mut command = Command::new(&rustfmt)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = command.stdin.take().unwrap();
    std::thread::spawn(move || {
        stdin
            .write_all(input.as_bytes())
            .expect("Failed to write to stdin");
    });

    let output = command.wait_with_output()?;
    if output.status.success() {
        Ok(String::from_utf8(output.stdout)?)
    } else {
        let err_str = String::from_utf8(output.stderr)?;
        if err_str.contains("Unrecognized option: 'unstable-features'") {
            Err(Error::Unstable(config.list_unstable()))
        } else {
            Err(Error::Rustfmt(err_str))
        }
    }
}

fn which_rustfmt(toolchain: ToolchainFilter) -> Option<PathBuf> {
    match env::var_os("RUSTFMT") {
        Some(which) => {
            if which.is_empty() {
                None
            } else {
                Some(PathBuf::from(which))
            }
        }
        None => match toolchain {
            ToolchainFilter::Any => toolchain_find::find_installed_component("rustfmt"),
            ToolchainFilter::Nightly => toolchain_find::find_nightly_installed_component("rustfmt"),
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::{config::Config, rustfmt, rustfmt_config, rustfmt_toolchain, Error};
    use newline_converter::dos2unix;
    use quote::quote;

    #[test]
    fn test_basics() {
        let code = quote! { struct Foo { bar: String } };
        assert_eq!(
            dos2unix(rustfmt(code).unwrap().as_str()),
            "struct Foo {\n    bar: String,\n}\n"
        );
    }

    #[test]
    fn test_doc_comments() {
        let comment = "This is a very long doc comment that could span \
        multiple lines of text. For the purposes of this test, we're hoping \
        that it gets formatted into a single, nice doc comment.";
        let code = quote! {
           #[doc = #comment]
           struct Foo { bar: String }
        };

        let config = Config {
            normalize_doc_attributes: Some(true),
            wrap_comments: Some(true),
            ..Default::default()
        };

        assert_eq!(
            dos2unix(rustfmt_config(config, code).unwrap().as_str()),
            r#"///This is a very long doc comment that could span multiple lines of text. For
/// the purposes of this test, we're hoping that it gets formatted into a
/// single, nice doc comment.
struct Foo {
    bar: String,
}
"#,
        );
    }

    #[test]
    fn test_narrow_call() {
        let code = quote! {
            async fn go() {
                let _ = Client::new().operation_id().send().await?;
            }
        };

        let config = Config {
            max_width: Some(45),
            ..Default::default()
        };

        assert_eq!(
            dos2unix(rustfmt_config(config, code).unwrap().as_str()),
            "async fn go() {
    let _ = Client::new()
        .operation_id()
        .send()
        .await?;
}\n"
        );
    }

    #[test]
    fn test_toolchain() {
        // Use the toolchain running this test, which rustup sets for the
        // processes cargo runs.
        let toolchain = std::env::var("RUSTUP_TOOLCHAIN").unwrap_or("stable".to_string());
        let code = quote! { struct Foo { bar: String } };
        assert_eq!(
            dos2unix(
                rustfmt_toolchain(&toolchain, Config::default(), code)
                    .unwrap()
                    .as_str()
            ),
            "struct Foo {\n    bar: String,\n}\n"
        );
    }

    #[test]
    fn test_no_toolchain() {
        let code = quote! { struct Foo { bar: String } };
        // A dated nightly that never existed. If rustup tried to install it, the
        // error would be that no release exists.
        let result = rustfmt_toolchain("nightly-1999-01-01", Config::default(), code);
        match result {
            Err(Error::NoToolchain(msg)) => assert!(msg.contains("is not installed"), "{msg}"),
            _ => panic!("unexpected result {result:?}"),
        }
    }
}
