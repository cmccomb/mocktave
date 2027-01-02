use std::borrow::Cow;
use std::fmt::{Debug, Display, Formatter};
use std::ops::{Index, IndexMut};
use std::{collections::HashMap, str::FromStr};

use regex::Captures;

use crate::OctaveType;

use human_regex::{
    any, beginning, digit, end, exactly, multi_line_mode, named_capture, one_or_more, text,
    whitespace, word, zero_or_more, zero_or_one,
};

/// Contains the workspace and captured output streams from an Octave evaluation.
#[derive(Clone)]
pub struct InterpreterResults {
    /// Raw workspace text saved by Octave.
    pub raw: String,
    /// Variables
    variables: HashMap<String, OctaveType>,
    /// Captured standard output.
    stdout: String,
    /// Captured standard error.
    stderr: String,
}

impl InterpreterResults {
    /// Get a variable by name, if it exists
    pub fn get(&self, name: &str) -> Option<OctaveType> {
        self.variables.get(name).cloned()
    }
    /// Get a variable by name and convert it to an `f64`, if the variable exists and is convertible.
    /// Octave's missing value `NA` is returned as `NaN`.
    pub fn get_scalar(&self, name: &str) -> Option<f64> {
        self.variables
            .get(name)
            .cloned()
            .and_then(|ot| ot.try_into_f64().ok())
    }
    /// Get a variable by name and convert it to an `(f64, f64)`, if the variable exists and is convertible.
    pub fn get_complex_scalar(&self, name: &str) -> Option<(f64, f64)> {
        self.variables
            .get(name)
            .cloned()
            .and_then(|ot| ot.try_into_tuple_f64().ok())
    }
    /// Get a variable by name and convert it ot a `Vec<Vec<f64>>`, if the variable exists and is
    /// convertible.
    pub fn get_matrix(&self, name: &str) -> Option<Vec<Vec<f64>>> {
        self.variables
            .get(name)
            .cloned()
            .and_then(|ot| ot.try_into_vec_f64().ok())
    }
    /// Get a variable by name and convert it to a `String`, if the variable exists and is convertible.
    pub fn get_string(&self, name: &str) -> Option<String> {
        self.variables
            .get(name)
            .cloned()
            .and_then(|ot| ot.try_into_string().ok())
    }
    /// Get a variable by name and convert it ot a `Vec<Vec<OctaveType>>`, if the variable exists and
    /// is convertible.
    pub fn get_cell_array(&self, name: &str) -> Option<Vec<Vec<OctaveType>>> {
        self.variables
            .get(name)
            .cloned()
            .and_then(|ot| ot.try_into_vec_octave_type().ok())
    }
    /// Get a variable without checking whether or not it exists first. Panics if variable doesn't
    /// exist.
    pub fn get_unchecked(&self, name: &str) -> OctaveType {
        self.variables
            .get(name)
            .cloned()
            .expect(&format!("The variable `{name}` does not exist"))
    }

    /// Return standard output captured during a successful evaluation.
    ///
    /// Behavior by backend:
    /// - **`native` and `bundled`:** contains only text written to Octave's standard output,
    ///   separate from [`Self::stderr`] and [`Self::raw`] (which contains only the saved text
    ///   workspace).
    /// - **`docker`:** Octave writes the saved workspace to stdout via `save("-", "*")`, so
    ///   stdout contains both script output and workspace text. If Docker combines stdout and
    ///   stderr into a single console stream (for example, under a PTY), the combined output is
    ///   reported here and [`Self::stderr`] is empty.
    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    /// Return standard error captured during a successful evaluation.
    ///
    /// Behavior by backend:
    /// - **`native` and `bundled`:** contains diagnostics and warnings written to Octave's
    ///   standard error, separate from [`Self::stdout`] and [`Self::raw`].
    /// - **`docker`:** contains frames received on Docker's stderr stream when streams are
    ///   multiplexed separately, or an empty string if Docker combines stdout and stderr into a
    ///   single console stream.
    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    pub(crate) fn with_streams(mut self, stdout: String, stderr: String) -> Self {
        self.stdout = stdout;
        self.stderr = stderr;
        self
    }
}
impl Default for InterpreterResults {
    fn default() -> Self {
        InterpreterResults {
            raw: "".to_string(),
            variables: Default::default(),
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

impl Display for InterpreterResults {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let keys = &mut self
            .variables
            .keys()
            .cloned()
            .collect::<Vec<String>>()
            .clone();
        keys.sort();
        for key in keys {
            write!(f, "\n\n{key} = \n{:#?}", &self.variables.get(key).unwrap())
                .expect("Could not write")
        }
        Ok(())
    }
}

impl Debug for InterpreterResults {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", &self.raw)
    }
}

impl From<String> for InterpreterResults {
    fn from(output: String) -> Self {
        // Read string payloads before normalizing line endings for the other matchers.
        let strings = parse_strings(&output);
        let mut results = InterpreterResults {
            raw: output,
            ..Default::default()
        };
        let output = if results.raw.contains("\r\n") {
            Cow::Owned(results.raw.replace("\r\n", "\n"))
        } else {
            Cow::Borrowed(results.raw.as_str())
        };

        // Make a scalar match and parse the output
        let scalar_match = multi_line_mode(
            beginning()
                + text("# name: ")
                + named_capture(one_or_more(word()), "name")
                + text("\n# type: scalar\n")
                + named_capture(exactly(1, beginning() + one_or_more(any()) + end()), "data"),
        );

        for capture in scalar_match.to_regex().captures_iter(&output) {
            let (name, value) = parse_scalar_capture(capture);
            results.variables.insert(name, OctaveType::Scalar(value));
        }

        // Make a complex scalar match and parse the output
        let complex_scalar_match = multi_line_mode(
            beginning()
                + text("# name: ")
                + named_capture(one_or_more(word()), "name")
                + text("\n# type: complex scalar\n")
                + named_capture(exactly(1, beginning() + one_or_more(any()) + end()), "data"),
        );

        for capture in complex_scalar_match.to_regex().captures_iter(&output) {
            let (name, im, re) = parse_complex_scalar_capture(capture);
            results
                .variables
                .insert(name, OctaveType::ComplexScalar(im, re));
        }

        // Make a string capture and parse the output
        for (name, value) in strings {
            results.variables.insert(name, OctaveType::String(value));
        }

        // Matrix data can contain blank lines and tabs. A line starting with
        // '#' begins the next header and belongs to that record.
        let matrix_match = regex::Regex::new(concat!(
            r"(?m)^# name: (?P<name>\w+)\n# type: (?P<type>matrix|diagonal matrix)\n",
            r"# rows: (?P<rows>[0-9]+)\n# columns: (?P<columns>[0-9]+)\n",
            r"(?P<data>(?:[ \t]*(?:[^# \t\n][^\n]*)?(?:\n|\z))*)",
        ))
        .expect("Matrix regex should compile.");

        for capture in matrix_match.captures_iter(&output) {
            let (name, value) = parse_matrix_capture(capture);
            results.variables.insert(name, OctaveType::Matrix(value));
        }

        // Make a cell-array match and parse the output
        let cell_array_match = multi_line_mode(
            beginning()
                + text("# name: ")
                + named_capture(one_or_more(word()), "name")
                + text("\n# type: cell")
                + text("\n# rows: ")
                + named_capture(one_or_more(digit()), "rows")
                + text("\n# columns: ")
                + named_capture(one_or_more(digit()), "columns"),
        );

        let cell_element_match = multi_line_mode(
            beginning()
                + named_capture(text("# name: <cell-element>\n"), "name")
                + text("# type: ")
                + named_capture(
                    one_or_more(word()) + zero_or_more(text(" ") + one_or_more(word())),
                    "type",
                )
                + zero_or_more(text("\n# rows: ") + named_capture(one_or_more(digit()), "rows"))
                + zero_or_more(
                    text("\n# columns: ") + named_capture(one_or_more(digit()), "columns"),
                )
                + zero_or_more(
                    text("\n# elements: ") + named_capture(one_or_more(digit()), "elements"),
                )
                + zero_or_more(
                    text("\n# length: ") + named_capture(one_or_more(digit()), "length"),
                )
                + zero_or_one(named_capture(
                    one_or_more(whitespace() + beginning() + one_or_more(any())),
                    "data",
                )),
        );

        results.variables.extend(parse_cell_array_capture(
            cell_array_match.to_regex().captures_iter(&output),
            cell_element_match.to_regex().captures_iter(&output),
        ));

        results
    }
}

impl Index<&str> for InterpreterResults {
    type Output = OctaveType;

    fn index(&self, index: &str) -> &Self::Output {
        &self.variables.get(index).unwrap()
    }
}

impl IndexMut<&str> for InterpreterResults {
    fn index_mut(&mut self, index: &str) -> &mut Self::Output {
        self.variables.get_mut(index).unwrap()
    }
}

fn parse_scalar_capture(capture: Captures) -> (String, f64) {
    (
        capture
            .name("name")
            .expect("Name not found")
            .as_str()
            .to_string(),
        parse_octave_float(
            capture
                .name("data")
                .expect("No value for scalar data.")
                .as_str(),
        )
        .expect("Could not parse f64 from string."),
    )
}

fn parse_complex_scalar_capture(capture: Captures) -> (String, f64, f64) {
    let string_we_want = &capture
        .name("data")
        .expect("No value for scalar data.")
        .as_str()
        .replace('\n', "")
        .replace("(", "")
        .replace(")", "");
    let imre = string_we_want.split(",").into_iter().collect::<Vec<&str>>();

    (
        capture
            .name("name")
            .expect("Name not found")
            .as_str()
            .to_string(),
        parse_octave_float(imre[0]).expect("Could not parse f64 from string."),
        parse_octave_float(imre[1]).expect("Could not parse f64 from string."),
    )
}

fn parse_octave_float(text: &str) -> Result<f64, std::num::ParseFloatError> {
    match text.trim() {
        "NA" => Ok(f64::NAN),
        value => value.parse(),
    }
}

fn parse_strings(output: &str) -> Vec<(String, String)> {
    let header = regex::Regex::new(
        r"(?m)^# name: (\w+)\r?\n# type: (?:sq_string|string)\r?\n# elements: ([0-9]+)\r?\n",
    )
    .expect("String header regex should compile.");
    let length_header = regex::Regex::new(r"^# length: ([0-9]+)\r?\n")
        .expect("String length regex should compile.");

    let mut parsed = Vec::new();
    let mut search_from = 0;

    while let Some(capture) = header.captures_at(output, search_from) {
        search_from = capture.get(0).expect("No string header found.").end();
        if let Ok(elements) = capture[2].parse() {
            if let Some((value, remaining)) =
                parse_string_rows(&output[search_from..], elements, &length_header)
            {
                parsed.push((capture[1].to_owned(), value));
                search_from = output.len() - remaining.len();
            }
        }
    }

    parsed
}

fn parse_string_rows<'a>(
    mut input: &'a str,
    elements: usize,
    length_header: &regex::Regex,
) -> Option<(String, &'a str)> {
    let mut rows = Vec::new();
    for _ in 0..elements {
        let header = length_header.captures(input)?;
        let length: usize = header[1].parse().ok()?;
        let data = &input[header.get(0)?.end()..];
        let (row, tail) = data.split_at_checked(length)?;
        input = tail
            .strip_prefix("\r\n")
            .or_else(|| tail.strip_prefix('\n'))?;
        rows.push(row);
    }
    Some((rows.join("\n"), input))
}

fn parse_string_capture(capture: Captures) -> (String, String) {
    let name = capture
        .name("name")
        .expect("Name not found")
        .as_str()
        .to_string();
    let value = capture.name("data").map_or("", |data| data.as_str());
    (name, value.to_owned())
}

fn parse_cell_array_capture(
    array_captures: regex::CaptureMatches,
    mut element_captures: regex::CaptureMatches,
) -> HashMap<String, OctaveType> {
    let mut output: HashMap<String, OctaveType> = HashMap::new();

    for cell_array in array_captures {
        let name = cell_array
            .name("name")
            .expect("Name not found")
            .as_str()
            .to_string();
        let rows = cell_array
            .name("rows")
            .expect("Name not found")
            .as_str()
            .to_string()
            .parse()
            .unwrap();
        let columns = cell_array
            .name("columns")
            .expect("Name not found")
            .as_str()
            .to_string()
            .parse()
            .unwrap();

        let mut value = vec![vec![OctaveType::Empty; columns]; rows];

        // Octave writes each column in full before starting the next one.
        for column in 0..value.first().map_or(0, Vec::len) {
            for row in &mut value {
                let cell_element = element_captures.next().unwrap();
                let element_type = cell_element.name("type").expect("Type not found").as_str();
                row[column] = match element_type {
                    "scalar" => OctaveType::Scalar(parse_scalar_capture(cell_element).1),
                    "complex scalar" => {
                        let (_, real, imaginary) = parse_complex_scalar_capture(cell_element);
                        OctaveType::ComplexScalar(real, imaginary)
                    }
                    "matrix" => OctaveType::Matrix(parse_matrix_capture(cell_element).1),
                    "sq_string" | "string" => OctaveType::String(
                        parse_string_capture(cell_element).1.replacen("\n", "", 1),
                    ),
                    "null_sq_string" | "null_string" => OctaveType::String(String::new()),
                    _ => OctaveType::Empty,
                }
            }
        }

        output.insert(name, OctaveType::CellArray(value));
    }

    output
}

fn parse_matrix_capture(capture: Captures) -> (String, Vec<Vec<f64>>) {
    let name = capture
        .name("name")
        .expect("Name not found")
        .as_str()
        .to_string();
    let rows = usize::from_str(capture.name("rows").expect("No key named rows.").as_str())
        .expect("Could not parse usize from string.");
    let columns = usize::from_str(
        capture
            .name("columns")
            .expect("No key named columns.")
            .as_str(),
    )
    .expect("Could not parse usize from string.");

    let mut matrix = vec![vec![0.0_f64; columns]; rows];
    let data = capture.name("data").map_or("", |data| data.as_str());
    let values = data
        .split_whitespace()
        .map(|element| parse_octave_float(element).unwrap_or(f64::NAN));
    if &capture["type"] == "diagonal matrix" {
        for (index, (row, value)) in matrix.iter_mut().take(columns).zip(values).enumerate() {
            row[index] = value;
        }
    } else {
        // Preserve the declared shape, with zeroes for any missing entries.
        for (entry, value) in matrix.iter_mut().flatten().zip(values) {
            *entry = value;
        }
    }

    (name, matrix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_line_breaks_in_workspace_strings() {
        let workspace = concat!(
            "# name: s\n# type: sq_string\n# elements: 1\n# length: 12\n",
            "first\nsecond\n\n\n",
            "# name: t\n# type: string\n# elements: 1\n# length: 2\nok\n\n\n",
            "# name: y\n# type: scalar\n42\n\n\n",
        );
        let result = InterpreterResults::from(workspace.to_owned());
        assert_eq!(result.get_string("s").as_deref(), Some("first\nsecond"));
        assert_eq!(result.get_string("t").as_deref(), Some("ok"));
        assert_eq!(result.get_scalar("y"), Some(42.0));
    }

    #[test]
    fn parses_string_byte_lengths_in_crlf_workspaces() {
        let workspace = concat!(
            "# name: s\r\n# type: sq_string\r\n# elements: 2\r\n",
            "# length: 13\r\ncafé\r\nsecond\r\n# length: 2\r\nok\r\n\r\n",
            "# name: y\r\n# type: scalar\r\n42\r\n\r\n",
        );
        let result = InterpreterResults::from(workspace.to_owned());
        assert_eq!(
            result.get_string("s").as_deref(),
            Some("café\r\nsecond\nok")
        );
        assert_eq!(result.get_scalar("y"), Some(42.0));
        assert_eq!(result.raw, workspace);
    }

    #[test]
    fn preserves_positions_in_cell_arrays() {
        use OctaveType::Scalar;

        let workspace = concat!(
            "# name: cells\n# type: cell\n# rows: 2\n# columns: 3\n",
            "# name: <cell-element>\n# type: scalar\n1\n\n\n",
            "# name: <cell-element>\n# type: scalar\n4\n\n\n\n",
            "# name: <cell-element>\n# type: scalar\n2\n\n\n",
            "# name: <cell-element>\n# type: scalar\n5\n\n\n\n",
            "# name: <cell-element>\n# type: scalar\n3\n\n\n",
            "# name: <cell-element>\n# type: scalar\n6\n\n\n\n\n\n",
            "# name: next\n# type: cell\n# rows: 1\n# columns: 1\n",
            "# name: <cell-element>\n# type: scalar\n7\n\n\n",
        );
        let result = InterpreterResults::from(workspace.to_owned());
        assert_eq!(
            result.get_cell_array("cells"),
            Some(vec![
                vec![Scalar(1.0), Scalar(2.0), Scalar(3.0)],
                vec![Scalar(4.0), Scalar(5.0), Scalar(6.0)],
            ])
        );
        assert_eq!(result.get_cell_array("next"), Some(vec![vec![Scalar(7.0)]]));
    }

    #[test]
    fn parses_empty_strings_as_present_values() {
        let workspace = concat!(
            "# name: single\n# type: sq_string\n# elements: 0\n\n\n",
            "# name: double\n# type: string\n# elements: 0\n\n\n",
            "# name: text\n# type: sq_string\n# elements: 1\n# length: 2\nok\n\n\n",
            "# name: cells\n# type: cell\n# rows: 1\n# columns: 3\n",
            "# name: <cell-element>\n# type: null_sq_string\n# elements: 0\n\n\n",
            "# name: <cell-element>\n# type: null_string\n# elements: 0\n\n\n",
            "# name: <cell-element>\n# type: sq_string\n# elements: 1\n# length: 2\nok\n\n\n",
        );
        let result = InterpreterResults::from(workspace.to_owned());
        assert_eq!(result.get_string("single").as_deref(), Some(""));
        assert_eq!(result.get_string("double").as_deref(), Some(""));
        assert_eq!(result.get_string("text").as_deref(), Some("ok"));
        assert_eq!(result.get_string("missing"), None);
        assert_eq!(
            result.get_cell_array("cells"),
            Some(vec![vec![
                OctaveType::String(String::new()),
                OctaveType::String(String::new()),
                OctaveType::String("ok".to_owned()),
            ]])
        );
    }

    #[test]
    fn reads_missing_scalar_values_as_nan() {
        let workspace = concat!(
            "# name: missing\n# type: scalar\nNA\n\n\n",
            "# name: ordinary_nan\n# type: scalar\nNaN\n\n\n",
            "# name: ordinary\n# type: scalar\n42\n\n\n",
            "# name: complex_value\n# type: complex scalar\n(3,NA)\n\n\n",
            "# name: cells\n# type: cell\n# rows: 1\n# columns: 1\n",
            "# name: <cell-element>\n# type: scalar\nNA\n\n\n",
        );
        let result = InterpreterResults::from(workspace.to_owned());
        assert!(result.get_scalar("missing").unwrap().is_nan());
        assert!(result.get_scalar("ordinary_nan").unwrap().is_nan());
        assert_eq!(result.get_scalar("ordinary"), Some(42.0));
        let (real, imaginary) = result.get_complex_scalar("complex_value").unwrap();
        assert_eq!(real, 3.0);
        assert!(imaginary.is_nan());
        let cells = result.get_cell_array("cells").unwrap();
        assert!(matches!(cells[0][0], OctaveType::Scalar(value) if value.is_nan()));
    }

    #[test]
    fn reads_complex_scalars_inside_cells() {
        use OctaveType::{ComplexScalar, Scalar};

        let workspace = concat!(
            "# name: c\n# type: cell\n# rows: 1\n# columns: 2\n",
            "# name: <cell-element>\n# type: complex scalar\n(2,3)\n\n\n\n",
            "# name: <cell-element>\n# type: scalar\n42\n\n\n\n",
        );
        let result = InterpreterResults::from(workspace.to_owned());

        assert_eq!(
            result.get_cell_array("c"),
            Some(vec![vec![ComplexScalar(2.0, 3.0), Scalar(42.0)]])
        );
    }

    #[test]
    fn parses_dense_matrix_entries_across_repeated_whitespace() {
        let result = InterpreterResults::from(
            concat!(
                "# name: dense\n",
                "# type: matrix\n",
                "# rows: 2\n",
                "# columns: 3\n",
                "1   2 NA\n",
                "4  5   6\n",
                "\n",
            )
            .to_owned(),
        );

        let matrix = result
            .get_matrix("dense")
            .expect("dense matrix should parse");
        assert_eq!(matrix.len(), 2);
        assert_eq!(matrix[0].len(), 3);
        assert_eq!(matrix[1].len(), 3);
        assert_eq!(matrix[0][0], 1.0);
        assert_eq!(matrix[0][1], 2.0);
        assert!(matrix[0][2].is_nan(), "NA should become NaN");
        assert_eq!(matrix[1][0], 4.0);
        assert_eq!(matrix[1][1], 5.0);
        assert_eq!(matrix[1][2], 6.0);
    }

    #[test]
    fn dense_matrix_whitespace_does_not_hide_the_next_record() {
        let header = "# name: dense\n# type: matrix\n# rows: 2\n# columns: 2\n";
        let following = "# name: following\n# type: matrix\n# rows: 1\n# columns: 2\n7 8\n";
        for data in ["1\t2\n3\t4\n", "1 2\n\n3 4\n", "1 2\n \t\n3 4\n"] {
            let result = InterpreterResults::from(format!("{header}{data}{following}"));
            assert_eq!(
                result.get_matrix("dense"),
                Some(vec![vec![1.0, 2.0], vec![3.0, 4.0]]),
                "matrix data: {data:?}"
            );
            assert_eq!(result.get_matrix("following"), Some(vec![vec![7.0, 8.0]]));
        }
    }

    #[test]
    fn respects_declared_dense_matrix_dimensions_with_short_or_extra_entries() {
        let short = InterpreterResults::from(
            "# name: short\n# type: matrix\n# rows: 2\n# columns: 2\n1 2\n3\n\n".to_owned(),
        );
        assert_eq!(
            short.get_matrix("short"),
            Some(vec![vec![1.0, 2.0], vec![3.0, 0.0]])
        );

        let extra = InterpreterResults::from(
            "# name: extra\n# type: matrix\n# rows: 2\n# columns: 2\n1 2\n3 4\n5 6\n\n".to_owned(),
        );
        assert_eq!(
            extra.get_matrix("extra"),
            Some(vec![vec![1.0, 2.0], vec![3.0, 4.0]])
        );
    }

    #[test]
    fn parses_diagonal_matrix_entries() {
        let result = InterpreterResults::from(
            "# name: diagonal\n# type: diagonal matrix\n# rows: 3\n# columns: 3\n1\n2\n3\n\n"
                .to_owned(),
        );
        assert_eq!(
            result.get_matrix("diagonal"),
            Some(vec![
                vec![1.0, 0.0, 0.0],
                vec![0.0, 2.0, 0.0],
                vec![0.0, 0.0, 3.0]
            ])
        );
    }

    #[test]
    fn exposes_distinct_stdout_and_stderr_while_preserving_raw_workspace() {
        let workspace = "# name: x\n# type: scalar\n42\n\n";
        let default_streams = InterpreterResults::from(workspace.to_owned());
        assert_eq!(default_streams.stdout(), "");
        assert_eq!(default_streams.stderr(), "");
        assert_eq!(default_streams.raw, workspace);

        let result = InterpreterResults::from(workspace.to_owned())
            .with_streams("progress message\n".to_owned(), "warning text\n".to_owned());
        assert_eq!(result.get_scalar("x"), Some(42.0));
        assert_eq!(result.stdout(), "progress message\n");
        assert_eq!(result.stderr(), "warning text\n");
        assert_eq!(result.raw, workspace);
    }
}
