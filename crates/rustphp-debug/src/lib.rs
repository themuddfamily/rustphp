//! RustPHP debugger: shared DAP client, PHP DBGp bridge, and optional Python backend.

pub mod backend_tasks;
pub mod backend_workspace;
#[cfg(feature = "python")]
mod bootstrap;
pub mod dap;
pub mod model;
pub mod php;
mod port;
pub mod protocol;
pub mod session;

pub use model::{
    Breakpoint, ColumnEncoding, CompletionItem, Completions, DebugOptions, ExceptionBreakpoints,
    ExceptionClassBreakpoint, StepInTarget,
};
pub use session::{
    DebugSession, DebugState, EvalResult, LaunchSetup, ReplEntry, ReplItem, Scope, StackFrame,
    Variable, Watch,
};

#[cfg(feature = "python")]
mod legacy_pydevd;
#[cfg(feature = "python")]
mod legacy_wire;

pub mod scientific;

#[cfg(test)]
mod feature_gate_tests {
    #[cfg(feature = "python")]
    #[test]
    fn python_build_includes_the_legacy_pydevd_translator() {
        let state = crate::legacy_pydevd::State::default();
        assert!(!state.finished);
        assert!(state.wire.is_empty());
    }

    #[cfg(not(feature = "python"))]
    #[test]
    fn php_only_build_rejects_legacy_pydevd_without_binding_a_socket() {
        let result =
            crate::dap::DapClient::listen_legacy("127.0.0.1:0", std::time::Duration::from_secs(1));
        assert!(result.is_err());
        assert!(result
            .err()
            .unwrap()
            .to_string()
            .contains("requires the python feature"));
    }

    #[cfg(not(feature = "python"))]
    #[test]
    fn php_only_build_rejects_debugpy_before_opening_a_transport() {
        let error = crate::DebugSession::attach_adapter(
            "127.0.0.1",
            65535,
            crate::DebugOptions::default(),
            Default::default(),
            "debugpy",
        )
        .err()
        .expect("debugpy must not connect in a PHP-only build");
        assert_eq!(error.to_string(), crate::session::PYTHON_UNAVAILABLE);

        // The same shared entry point still reaches the PHP adapter validation.
        let php_error = crate::DebugSession::attach_adapter(
            "",
            0,
            crate::DebugOptions::default(),
            Default::default(),
            "php",
        )
        .err()
        .expect("invalid PHP endpoint must be validated");
        assert!(php_error.to_string().contains("Specify adapter host"));

        let error = crate::DebugSession::launch(
            1,
            &rustphp_project::RunConfig::default(),
            None,
            std::path::Path::new("."),
            crate::LaunchSetup::default(),
        )
        .err()
        .expect("debugpy must not spawn in a PHP-only build");
        assert_eq!(error.to_string(), crate::session::PYTHON_UNAVAILABLE);
    }

    #[cfg(not(feature = "python"))]
    #[test]
    fn php_only_session_entry_points_reject_python_before_transport_setup() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/php_only_adapter_gates.json"
        ))
        .unwrap();
        for adapter in fixture["python_adapters"].as_array().unwrap() {
            let error = crate::DebugSession::attach_adapter(
                "127.0.0.1",
                65535,
                crate::DebugOptions::default(),
                Default::default(),
                adapter.as_str().unwrap(),
            )
            .err()
            .expect("a Python adapter cannot connect in a PHP-only build");
            assert_eq!(error.to_string(), crate::session::PYTHON_UNAVAILABLE);
        }
        let detached = [
            crate::DebugSession::attach_endpoint(
                "not-an-ip-address",
                0,
                crate::DebugOptions::default(),
                Default::default(),
            ),
            crate::DebugSession::listen_pydevd(
                "not-an-ip-address",
                0,
                crate::DebugOptions::default(),
                Default::default(),
            ),
            crate::DebugSession::listen_pydevd_legacy(
                "not-an-ip-address",
                0,
                crate::DebugOptions::default(),
                Default::default(),
            ),
        ];
        for result in detached {
            let error = result
                .err()
                .expect("Python-only session must reject before endpoint validation");
            assert_eq!(error.to_string(), crate::session::PYTHON_UNAVAILABLE);
        }
        let error = crate::DebugSession::attach_adapter(
            "",
            0,
            crate::DebugOptions::default(),
            Default::default(),
            fixture["shared_adapter"].as_str().unwrap(),
        )
        .err()
        .expect("PHP adapter still performs transport validation");
        assert!(error.to_string().contains("Specify adapter host"));
    }

    #[cfg(feature = "python")]
    #[test]
    fn python_build_embeds_debugpy_bootstrap() {
        assert!(crate::bootstrap::PYTHON.contains("debugpy.listen"));
    }

    #[test]
    fn php_dbgp_codec_stays_available_in_both_modes() {
        let encoded = crate::php::dbgp::base64_encode(b"<?php echo 'ready';");
        assert_eq!(
            crate::php::dbgp::base64_decode(&encoded).as_deref(),
            Some(b"<?php echo 'ready';".as_slice())
        );
    }
}
