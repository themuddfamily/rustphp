//! Integration tests of rustphp-analysis, one binary (each former tests/*.rs file is a
//! module of the same name, so test paths keep the old file stem).

#[cfg(feature = "python")]
mod bool_op_truthiness;
#[cfg(feature = "python")]
mod callable_signature_inspection;
#[cfg(feature = "python")]
mod class_object_arguments;
#[cfg(feature = "python")]
mod collection_alias_members;
#[cfg(feature = "python")]
mod constructor_dual_signatures;
#[cfg(feature = "python")]
mod constructor_typecheck;
mod core_inspection_feature_gate;
#[cfg(feature = "python")]
mod cross_module_export_inspections;
#[cfg(feature = "python")]
mod django_real_install;
#[cfg(feature = "python")]
mod editorconfig_language;
#[cfg(feature = "python")]
mod enum_generalisation_inspections;
#[cfg(feature = "python")]
mod framework_tool_contracts;
#[cfg(feature = "python")]
mod generic_argument_inspection;
#[cfg(feature = "python")]
mod grammar_policy;
#[cfg(feature = "python")]
mod inspection_contracts;
#[cfg(feature = "python")]
mod inspection_infrastructure;
#[cfg(feature = "python")]
mod inspection_style_backend_contracts;
#[cfg(feature = "python")]
mod keyword_unpack_controls;
#[cfg(feature = "python")]
mod match_finite_family_exhaustion;
#[cfg(feature = "python")]
mod million_line_project;
#[cfg(feature = "python")]
mod narrowed_tuple_inspection_native;
#[cfg(feature = "python")]
mod narrowing_cost;
#[cfg(feature = "python")]
mod narrowing_match_domain_retirement;
#[cfg(feature = "python")]
mod narrowing_match_exhaustiveness_never;
#[cfg(feature = "python")]
mod never_argument_consumers;
#[cfg(feature = "python")]
mod never_import_alias_consumers;
#[cfg(feature = "python")]
mod never_import_alias_edge_retirement;
#[cfg(feature = "python")]
mod never_import_alias_member_retirement;
mod php_million_line_project;
mod php_runtime_stub_policy;
#[cfg(feature = "python")]
mod protocol_argument_inspection;
mod python_inspection_gate;
mod python_typecheck_gate;
#[cfg(feature = "python")]
mod references_names;
#[cfg(feature = "python")]
mod security_contracts;
mod semantic_boundary;
#[cfg(feature = "python")]
mod syntax_compatibility;
#[cfg(feature = "python")]
mod synthesized_ordering_contracts;
#[cfg(feature = "python")]
mod terminal_authority_many_functions;
#[cfg(feature = "python")]
mod tuple_subscript_precision_controls;
#[cfg(feature = "python")]
mod type_capability_inspections;
#[cfg(feature = "python")]
mod type_checking_contracts;
#[cfg(feature = "python")]
mod unbound_cfg_edges;
#[cfg(feature = "python")]
mod unbound_class_body_completions;
#[cfg(feature = "python")]
mod unbound_class_typeparams;
#[cfg(feature = "python")]
mod unbound_comparison_chain_consumers;
#[cfg(feature = "python")]
mod unbound_completion_controls;
#[cfg(feature = "python")]
mod unbound_empty_continuation_cfg;
#[cfg(feature = "python")]
mod unbound_empty_literal_cfg;
#[cfg(feature = "python")]
mod unbound_expression_additional;
#[cfg(feature = "python")]
mod unbound_expression_completions;
#[cfg(feature = "python")]
mod unbound_finally_completions;
#[cfg(feature = "python")]
mod unbound_implicit_operation_consumers;
#[cfg(feature = "python")]
mod unbound_native_nonempty_consumers;
#[cfg(feature = "python")]
mod unbound_nested_class_freecell;
#[cfg(feature = "python")]
mod unbound_numeric_unary;
#[cfg(feature = "python")]
mod unbound_property_operation_consumer;
#[cfg(feature = "python")]
mod unbound_reaching_reconciliation_controls;
#[cfg(feature = "python")]
mod unbound_standard_protocol_consumers;
#[cfg(feature = "python")]
mod unbound_terminal_producer_consumers;
#[cfg(feature = "python")]
mod unbound_with_lifecycle;
#[cfg(feature = "python")]
mod unbound_with_lifecycle_controls;
#[cfg(feature = "python")]
mod unbound_with_lifecycle_corrections;
#[cfg(feature = "python")]
mod unpack_kwargs_inspection;
