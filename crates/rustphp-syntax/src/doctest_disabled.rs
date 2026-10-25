//! Doctest discovery is available only with the optional Python feature.
use crate::{Parse, TextRange, TextSize};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExampleLine {
    pub prompt: TextRange,
    pub code: TextRange,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocTest {
    pub literal: TextRange,
    pub qualified: String,
    pub lines: Vec<ExampleLine>,
    pub raw: bool,
}

pub fn discover(_source: &str, _parse: &Parse) -> Vec<DocTest> {
    Vec::new()
}

pub fn completion_source(
    _source: &str,
    _test: &DocTest,
    _caret: TextSize,
) -> Option<(String, TextSize, TextRange)> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_php_build_does_not_discover_python_docstring_tests() {
        let source = "def f():\n    '''>>> 1 + 1\n    2'''\n";
        assert!(super::discover(source, &crate::parse(source)).is_empty());
    }
}
