use crate::php::{inspect_with, registry::ARGUMENT_TYPE, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn errors(code: &str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/p/main.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == ARGUMENT_TYPE)
        .map(|p| code[std::ops::Range::<usize>::from(p.diagnostic.range)].into())
        .collect()
}
#[test]
fn literal_case_argument_contracts_reject_other_cases_without_rejecting_enum_family() {
    let code="<?php enum State:string{case Open='open';case Closed='closed';const Alias=self::Open;}/** @param State::Open $state */function onlyOpen(State $state){}onlyOpen(State::Open);onlyOpen(State::Alias);onlyOpen(State::Closed);function family(State $state){}family(State::Open);";
    assert_eq!(errors(code), ["State::Closed"]);
}
#[test]
fn enum_case_conditioned_input_contracts_use_identity_not_backing_values() {
    let code="<?php enum State:string{case Open='open';case Closed='closed';}/** @param ($state is State::Open ? positive-int : negative-int) $number */function accept(State $state,int $number){}accept(State::Open,1);accept(State::Closed,-1);accept(State::Open,-1);accept(number:1,state:State::Closed);";
    assert_eq!(errors(code), ["-1", "1"]);
}
#[test]
fn variable_case_contracts_use_live_literal_inference() {
    let code="<?php enum Mode{case A;case B;}/** @param Mode::A $value */function accept(Mode $value){}$known=Mode::B;accept($known);";
    assert_eq!(errors(code), ["$known"]);
}
