//! Tests of the `ncp` command line against local fixture servers.
//!
//! Each test runs the binary with a clean environment and its own `HOME`
//! and XDG directories. stdout is a pipe. The output is JSON, because
//! `Home::run` adds `--output-format json`.

// Test code can use unwrap: a panic is a test failure.
#![allow(clippy::unwrap_used)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod common;

use common::{Home, NCP, Run};
use ncp_testkit::{
    Mode,
    auth_server::{AuthSettings, MetadataDocuments, Registration},
    serve_http, serve_http_with,
};
use serde_json::{Value, json};

const FIXTURE: &str = env!("CARGO_BIN_EXE_ncp-fixture");

fn stdio(mode: &str) -> Value {
    json!({"command": FIXTURE, "args": [mode]})
}

fn text_of(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[test]
fn server_list_without_configuration_file_says_so_and_creates_no_file() {
    let home = Home::new("no-config");
    let run = home.run(&["server", "list"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout(), json!({"servers": [], "invalid": []}));
    let hint = &run.stderr()[0]["hint"]["message"];
    assert!(hint.as_str().unwrap().contains("does not exist"), "{hint}");
    assert!(!home.config_path().exists());
}

#[test]
fn server_list_shows_servers_invalid_entries_and_unknown_keys() {
    let home = Home::new("list");
    home.configure(&json!({
        "local": {"command": "srv", "args": ["-v", "a b"], "disabled": true},
        "remote": {"type": "http", "url": "https://example.com/mcp"},
        "broken": {"url": "https://example.com/mcp"}
    }));
    let run = home.run(&["server", "list"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let file = home.config_path();
    assert_eq!(
        run.stdout(),
        json!({
            "servers": [
                {"name": "local", "transport": "stdio", "target": "srv -v 'a b'",
                 "scope": "global", "file": file},
                {"name": "remote", "transport": "http", "target": "https://example.com/mcp",
                 "scope": "global", "file": file}
            ],
            "invalid": [{"name": "broken", "scope": "global", "file": file,
                "error": "The entry has a `url` but no `type`", "causes": []}]
        })
    );
    assert_eq!(
        run.warnings(),
        [json!({"server": "local",
            "message": format!(
                "The entry of the server `local` in `{}` has the unknown key `disabled`. \
                 ncp ignores it.",
                file.display()
            ),
            "data": [], "causes": [], "hints": []})]
    );
}

#[test]
fn configuration_file_that_does_not_parse_is_a_usage_error() {
    let home = Home::new("bad-config");
    let path = home.config_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{").unwrap();
    let run = home.run(&["server", "list"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert!(run.stdout_is_empty());
    let error = run.error();
    assert_eq!(error["code"], "usage");
    assert_eq!(
        error["message"],
        format!("The configuration file `{}` is not valid", path.display())
    );
    assert_eq!(error["causes"][0], "The file is not valid JSONC");
    assert_eq!(error["causes"].as_array().unwrap().len(), 2, "{error}");
}

#[test]
fn tool_list_gives_mcp_tool_objects_and_names_server_instructions() {
    let home = Home::new("tool-list");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let output = run.stdout();
    assert_eq!(output["server"], "fx");
    assert_eq!(output["tools"][0]["name"], "echo");
    assert_eq!(
        output["tools"][0]["inputSchema"]["properties"]["text"]["type"],
        "string"
    );
    let hint = run.stderr()[0]["hint"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(hint.contains("ncp server show fx"), "{hint}");
}

#[test]
fn server_show_gives_the_handshake_data_with_instructions() {
    let home = Home::new("server-show");
    home.configure(&json!({"fx": stdio("legacy")}));
    let run = home.run(&["server", "show", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let output = run.stdout();
    assert_eq!(output["server"], "fx");
    assert_eq!(output["protocolVersion"], "2025-11-25");
    assert_eq!(
        output["instructions"],
        "Fixture server for the tests of ncp."
    );
    assert!(output["capabilities"]["tools"].is_object());
    assert!(
        output["target"]
            .as_str()
            .unwrap()
            .ends_with("ncp-fixture legacy")
    );
}

#[test]
fn tool_show_gives_the_tool_and_tool_call_help_gives_the_same() {
    let home = Home::new("tool-show");
    home.configure(&json!({"fx": stdio("modern")}));
    let show = home.run(&["tool", "show", "fx", "wait"]);
    assert_eq!(show.code(), 0, "{}", show.describe());
    assert_eq!(show.stdout()["tool"]["name"], "wait");
    let help = home.run(&["tool", "call", "fx", "wait", "--help"]);
    assert_eq!(help.code(), 0, "{}", help.describe());
    assert_eq!(help.stdout(), show.stdout());
}

#[test]
fn tool_call_reads_key_value_arguments_with_the_schema_types() {
    let home = Home::new("call-pairs");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "wait", "ms=10"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "done");
    let run = home.run(&["tool", "call", "fx", "echo", "text=123"]);
    assert_eq!(text_of(&run.stdout()), "123");
}

#[test]
fn tool_call_reads_a_json_object_from_an_argument_or_stdin() {
    let home = Home::new("call-json");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "echo", r#"{"text": "from json"}"#]);
    assert_eq!(text_of(&run.stdout()), "from json");
    let run = home.run_with_stdin(&["tool", "call", "fx", "echo", "-"], r#"{"text": "piped"}"#);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "piped");
}

#[test]
fn tool_call_checks_arguments_before_the_call_unless_told_not_to() {
    let home = Home::new("call-check");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "wait", "ms=soon"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert!(run.stdout_is_empty());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The arguments do not match the input schema of the tool `wait` of the server `fx`:"
    );
    let data = error["data"].to_string();
    assert!(data.contains("/ms:"), "{data}");
    assert!(data.contains("ms (integer, optional)"), "{data}");
    assert!(
        common::hints(&error)[0].starts_with("To call the tool, run `ncp tool call fx wait"),
        "{error}"
    );
    let run = home.run(&[
        "tool",
        "call",
        "fx",
        "echo",
        "--no-validate",
        r#"{"text": 5}"#,
    ]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[test]
fn tool_error_result_goes_to_stdout_with_exit_1() {
    let home = Home::new("call-tool-error");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "fail", "text=bad"]);
    assert_eq!(run.code(), 1, "{}", run.describe());
    assert_eq!(run.stdout()["isError"], true);
    assert_eq!(run.error()["code"], "tool");
}

#[test]
fn input_required_result_goes_to_stdout_with_exit_5() {
    let home = Home::new("call-input-required");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "ask"]);
    assert_eq!(run.code(), 5, "{}", run.describe());
    assert_eq!(run.stdout()["requestState"], "state-1");
    assert_eq!(run.error()["code"], "input_required");
}

#[test]
fn text_of_a_call_shows_the_structured_content_after_the_blocks() {
    let home = Home::new("call-structured");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run_with_default_format(&["tool", "call", "fx", "summary"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout_text(),
        "Found 1 user.\n[resource fixture://note]\nA note\n[{\"id\":\"1\",\"name\":\"Alice\"}]\n"
    );
    let home = home.set("NCP_TEST_STDOUT_TTY", "1");
    let run = home.run_with_default_format(&["tool", "call", "fx", "summary"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        run.stdout_text()
            .ends_with("A note\n[\n  {\n    \"id\": \"1\",\n    \"name\": \"Alice\"\n  }\n]\n"),
        "{}",
        run.describe()
    );
}

#[test]
fn text_of_an_input_required_result_is_one_line_in_a_pipe() {
    let home = Home::new("call-input-required-text");
    home.configure(&json!({"fx": stdio("modern")}));
    for command in [
        ["tool", "call", "fx", "ask"],
        ["resource", "read", "fx", "fixture://ask"],
        ["prompt", "get", "fx", "ask"],
    ] {
        let run = home.run_with_default_format(&command);
        assert_eq!(run.code(), 5, "{}", run.describe());
        let stdout = run.stdout_text();
        assert_eq!(stdout.lines().count(), 1, "{stdout}");
        assert!(
            stdout.contains(r#""resultType":"input_required""#),
            "{stdout}"
        );
    }
}

// The usage error of a command in the JSON output. The text output has the
// same message and hints.
fn usage_error(home: &Home, args: &[&str]) -> Value {
    let run = home.run(args);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    let text = home.run_with_default_format(args);
    assert_eq!(text.code(), 2, "{}", text.describe());
    let stderr = text.stderr_text();
    let message = error["message"].as_str().unwrap();
    assert!(
        stderr.starts_with(&format!("error: {message}\n")),
        "{stderr}"
    );
    for hint in common::hints(&error) {
        assert!(stderr.contains(&format!("\nhint: {hint}\n")), "{stderr}");
    }
    error
}

// Two command lines give the same exit code, result and error.
fn same_output(home: &Home, args: &[&str], other: &[&str]) {
    let (run, other) = (home.run(args), home.run(other));
    assert_eq!(run.code(), other.code(), "{}", run.describe());
    assert_eq!(run.stdout_text(), other.stdout_text(), "{}", run.describe());
    if run.code() != 0 {
        assert_eq!(run.error(), other.error(), "{}", run.describe());
    }
}

fn not_configured(home: &Home, word: &str) -> String {
    format!(
        "No server `{word}` is configured in `{}`",
        home.config_path().display()
    )
}

const SERVER_LIST: &str = "To see the configured servers, run `ncp server list`";

#[test]
fn joined_server_and_tool_name_runs_as_two_words() {
    let home = Home::new("joined");
    home.configure(&json!({"github": stdio("modern")}));
    let run = home.run(&["tool", "call", "github.echo", "text=hi"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "hi");
    let run = home.run_with_stdin(
        &["tool", "call", "github/echo", "-"],
        r#"{"text": "piped"}"#,
    );
    assert_eq!(text_of(&run.stdout()), "piped");
    let run = home.run(&["tool", "call", "github.echo", r#"{"text": "json"}"#]);
    assert_eq!(text_of(&run.stdout()), "json");
    for args in [
        ["tool", "show", "github:echo"].as_slice(),
        &["tool", "call", "github.echo", "--help"],
    ] {
        let run = home.run(args);
        assert_eq!(run.code(), 0, "{}", run.describe());
        assert_eq!(
            run.stdout(),
            home.run(&["tool", "show", "github", "echo"]).stdout()
        );
    }
}

#[test]
fn joined_server_and_prompt_name_runs_as_two_words() {
    let home = Home::new("joined-prompt");
    home.configure(&json!({"loc": stdio("modern")}));
    let run = home.run(&["prompt", "get", "loc.greet", "name=Ada"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout()["messages"][0]["content"]["text"],
        "Hello, Ada!"
    );
    for (joined, two) in [
        ["loc.review"].as_slice(),
        &["loc.review", "k=v"],
        &["loc.a=b"],
    ]
    .into_iter()
    .zip([
        ["loc", "review"].as_slice(),
        &["loc", "review", "k=v"],
        &["loc", "a=b"],
    ]) {
        same_output(
            &home,
            &[["prompt", "get"].as_slice(), joined].concat(),
            &[["prompt", "get"].as_slice(), two].concat(),
        );
    }
    let error = home.run(&["prompt", "get", "loc.a=b"]).error();
    assert_eq!(error["message"], "The server `loc` refused `prompts/get`");
    assert_eq!(error["causes"], json!(["no prompt a=b"]));
}

#[test]
fn prompt_word_in_a_form_of_the_tool_arguments_is_the_prompt_name() {
    let home = Home::new("prompt-forms");
    home.configure(&json!({"loc": stdio("modern")}));
    for prompt in ["-", r#"{"a":1}"#] {
        let error = usage_error(&home, &["prompt", "get", "loc", prompt]);
        assert_eq!(error["message"], "The server `loc` refused `prompts/get`");
        assert_eq!(error["causes"], json!([format!("no prompt {prompt}")]));
        assert_eq!(
            common::hints(&error),
            ["To see the prompts of the server, run `ncp prompt list loc`"]
        );
    }
}

#[test]
fn joined_word_with_another_next_word_names_the_list_of_the_server() {
    let home = Home::new("joined-next");
    home.configure(&json!({"loc": stdio("modern")}));
    for (args, what) in [
        (["tool", "call", "loc.search", "query"].as_slice(), "tool"),
        (&["tool", "show", "loc.search", "extra"], "tool"),
        (&["prompt", "get", "loc.review", "x"], "prompt"),
        (&["prompt", "get", "loc.review", "-"], "prompt"),
        (&["prompt", "get", "loc.review", r#"{"a":1}"#], "prompt"),
    ] {
        let error = usage_error(&home, args);
        assert_eq!(
            error["message"],
            format!("`{}` joins a server name and a {what} name", args[2])
        );
        assert_eq!(
            error["hints"],
            json!([{"message": format!("To see the {what}s of the server, run `ncp {what} list loc`"),
                "command": format!("ncp {what} list loc")}])
        );
    }
}

#[test]
fn joined_word_in_another_command_names_the_server_part() {
    let home = Home::new("joined-other");
    home.configure(&json!({"loc": stdio("modern")}));
    for command in [["server", "show"], ["resource", "list"], ["prompt", "list"]] {
        let error = usage_error(&home, &[command[0], command[1], "loc.search"]);
        assert_eq!(error["message"], not_configured(&home, "loc.search"));
        assert_eq!(common::hints(&error), ["Did you mean `loc`?", SERVER_LIST]);
    }
    let error = usage_error(&home, &["tool", "show", "nope.search"]);
    assert_eq!(error["message"], not_configured(&home, "nope.search"));
    assert_eq!(common::hints(&error), [SERVER_LIST]);
}

#[test]
fn key_of_an_entry_from_another_client_gives_the_error_of_the_entry() {
    let home = Home::new("entry-key");
    let key = "io.github.github/github-mcp-server";
    home.configure(&json!({key: {"type": "http", "url": "https://api.example/mcp/"}}));
    let error = usage_error(&home, &["tool", "list", key]);
    assert_eq!(
        error["message"],
        format!(
            "The entry of the server `{key}` in `{}` is not valid",
            home.config_path().display()
        )
    );
}

#[test]
fn url_in_place_of_a_server_name_gives_only_the_hint_to_list_the_servers() {
    let home = Home::new("url");
    home.configure(&json!({"loc": {"type": "http", "url": "http://127.0.0.1:9/mcp"}}));
    for url in [
        "https://mcp.example/mcp",
        "http://127.0.0.1:9/mcp",
        "https://x.example/mcp",
        "HTTPS://x.example/mcp",
    ] {
        for args in [
            ["tool", "list", url].as_slice(),
            &["tool", "call", url, "q=x"],
            &["prompt", "get", url],
            &["server", "remove", url],
            &["auth", "login", url],
        ] {
            let error = usage_error(&home, args);
            assert_eq!(error["message"], not_configured(&home, url));
            assert_eq!(
                error["hints"],
                json!([{"message": SERVER_LIST, "command": "ncp server list"}]),
                "{args:?}"
            );
        }
    }
}

#[test]
fn server_add_with_the_url_first_names_the_order() {
    let home = Home::new("add-swapped");
    let error = usage_error(&home, &["server", "add", "https://x.example/mcp", "foo"]);
    assert_eq!(
        error["message"],
        "ncp cannot add the server `https://x.example/mcp`"
    );
    assert_eq!(
        error["hints"],
        json!([{"message": "If `foo` is the server name, give it before the URL"}])
    );
    // A URL that `server add` refuses, or a next word that is not a server
    // name, gets no hint.
    for args in [
        ["server", "add", "http://x.example/mcp", "foo"],
        ["server", "add", "https://x.example/mcp", "f o"],
    ] {
        assert_eq!(usage_error(&home, &args)["hints"], json!([]));
    }
}

#[test]
fn tool_call_help_with_a_joined_word_loads_the_configuration_first() {
    let home = Home::new("joined-help");
    std::fs::create_dir_all(home.config_path().parent().unwrap()).unwrap();
    std::fs::write(home.config_path(), "{").unwrap();
    let error = usage_error(&home, &["tool", "call", "nope.search", "--help"]);
    assert_eq!(
        error["message"],
        format!(
            "The configuration file `{}` is not valid",
            home.config_path().display()
        )
    );
    for word in ["https://x.example/mcp", "nope"] {
        let run = home.run(&["tool", "call", word, "--help"]);
        assert_eq!(run.code(), 0, "{}", run.describe());
        assert!(
            run.stdout_text().starts_with("Call a tool"),
            "{}",
            run.describe()
        );
    }
    home.configure(&json!({"loc": stdio("modern")}));
    let run = home.run(&["tool", "call", "nope.search", "--help"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        run.stdout_text().starts_with("Call a tool"),
        "{}",
        run.describe()
    );
}

#[test]
fn tool_call_help_with_the_key_of_an_entry_shows_the_help() {
    let home = Home::new("key-help");
    home.configure(&json!({"loc": stdio("modern"), "loc.search": stdio("modern")}));
    let run = home.run(&["tool", "call", "loc.search", "--help"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        run.stdout_text().starts_with("Call a tool"),
        "{}",
        run.describe()
    );
}

#[test]
fn argument_in_place_of_the_tool_gives_missing_tool_name() {
    let home = Home::new("missing-tool");
    home.configure(&json!({"github": stdio("modern")}));
    let run = home.run(&["tool", "call", "github", "q=x"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(error["message"], "The command line has no tool name");
    assert_eq!(
        error["causes"],
        json!(["The word `q=x` is a tool argument"])
    );
    assert_eq!(error["hints"][0]["command"], "ncp tool list github");
}

#[test]
fn argument_joined_in_place_of_the_tool_gives_missing_tool_name() {
    let home = Home::new("joined-argument");
    home.configure(&json!({"loc": stdio("modern")}));
    let helps: [&[&str]; 2] = [&[], &["--help"]];
    for help in helps {
        let joined = [["tool", "call", "loc.a=b"].as_slice(), help].concat();
        let error = usage_error(&home, &joined);
        assert_eq!(error["message"], "The command line has no tool name");
        assert_eq!(
            error["causes"],
            json!(["The word `a=b` is a tool argument"])
        );
        same_output(
            &home,
            &joined,
            &[["tool", "call", "loc", "a=b"].as_slice(), help].concat(),
        );
    }
}

#[test]
fn prompt_get_with_no_prompt_name_names_the_prompt_list() {
    let home = Home::new("missing-prompt");
    home.configure(&json!({"loc": stdio("modern")}));
    let error = usage_error(&home, &["prompt", "get", "loc"]);
    assert_eq!(error["message"], "The command line has no prompt name");
    assert_eq!(
        error["hints"],
        json!([{"message": "To see the prompts of the server, run `ncp prompt list loc`",
            "command": "ncp prompt list loc"}])
    );
    let run = home.run(&["prompt", "get", "--help"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        run.stdout_text().contains(" <SERVER> [PROMPT] "),
        "{}",
        run.describe()
    );
}

#[test]
fn unknown_server_comes_before_the_checks_of_the_command_line() {
    let home = Home::new("lookup-first");
    home.configure(&json!({"loc": stdio("modern")}));
    for args in [
        ["tool", "call", "nope"].as_slice(),
        &["prompt", "get", "nope"],
        &["prompt", "get", "nope", "review", "bad"],
        &["tool", "call", "nope", "search", "bad"],
    ] {
        let error = usage_error(&home, args);
        assert_eq!(error["message"], not_configured(&home, "nope"), "{args:?}");
        assert_eq!(common::hints(&error), [SERVER_LIST]);
    }
}

#[test]
fn unknown_server_and_unknown_tool_name_the_command_that_lists_them() {
    let home = Home::new("unknown");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "list", "nope"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        format!(
            "No server `nope` is configured in `{}`",
            home.config_path().display()
        )
    );
    assert_eq!(
        run.error()["hints"],
        json!([{"message": "To see the configured servers, run `ncp server list`",
            "command": "ncp server list"}])
    );
    let run = home.run(&["tool", "call", "fx", "nope"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(run.error()["message"], "The server `fx` has no tool `nope`");
    assert_eq!(
        run.hints(),
        ["To see the tools of the server, run `ncp tool list fx`"]
    );
}

#[test]
fn unset_variable_in_args_gives_a_usage_error_with_the_fix() {
    let home = Home::new("unset-args");
    home.configure(&json!({"fx": {"command": FIXTURE, "args": ["${env:FIXTURE_MODE}"]}}));
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        format!(
            "The entry of the server `fx` in `{}` is not valid",
            home.config_path().display()
        )
    );
    assert_eq!(
        error["causes"],
        json!([
            "The field `args[0]` is not valid",
            "The variable `FIXTURE_MODE` is not set"
        ])
    );
    assert_eq!(
        run.hints(),
        [
            "ncp puts a stored secret only into `env`, `headers` and `oauth.clientSecret` values. To set the variable, \
          run `export FIXTURE_MODE=<value>`. Then run the command again."
        ]
    );
    let home = home.set("FIXTURE_MODE", "modern");
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
}

fn env_server() -> Value {
    json!({"fx": {"command": FIXTURE, "args": ["modern"],
        "env": {"TOKEN": "${env:FIXTURE_TOKEN}"}}})
}

fn env_value(home: &Home) -> Run {
    home.run(&["tool", "call", "fx", "env", "name=TOKEN"])
}

#[test]
fn name_that_no_place_has_names_the_secret_set_command() {
    let home = Home::new("unset-env").with_fake_keychain();
    home.configure(&env_server());
    let run = env_value(&home);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The variable `FIXTURE_TOKEN` is not set, and no credential store has a value for stdio servers. \
         ncp did not start the server `fx`."
    );
    assert_eq!(
        error["hints"],
        json!([
            {"message": "To store the value, run `ncp secret set FIXTURE_TOKEN --server fx`"},
            {"message": "To see the stored items and their destinations, run `ncp secret list`",
                "command": "ncp secret list"}
        ])
    );
    assert_eq!(error["destination"], Value::Null);
}

#[test]
fn name_with_no_native_store_names_the_file_option() {
    let home = Home::new("no-native");
    home.configure(&env_server());
    let run = env_value(&home);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let file_hint = "To store the value in the credential file, run \
                     `ncp secret set FIXTURE_TOKEN --server fx --credential-store file`";
    assert_eq!(run.error()["hints"], json!([{"message": file_hint}]));
    let run = home.run_with_stdin(&["secret", "set", "FIXTURE_TOKEN"], "v\n");
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(run.error()["hints"], json!([{"message": file_hint}]));
}

#[test]
fn value_from_the_credential_file_expands_in_env_and_the_environment_wins() {
    let home = Home::new("file-secret");
    home.configure(&env_server());
    let run = home.run_with_stdin(
        &[
            "secret",
            "set",
            "FIXTURE_TOKEN",
            "--credential-store",
            "file",
        ],
        "from-file\n",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout(),
        json!({"name": "FIXTURE_TOKEN", "credentialStore": "file", "destination": null,
            "servers": ["fx"]})
    );
    let path = home.root.join("state/ncp/credentials.json");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(text_of(&env_value(&home).stdout()), "from-file");
    let home = home.set("FIXTURE_TOKEN", "from-env");
    assert_eq!(text_of(&env_value(&home).stdout()), "from-env");
}

// `ncp` clears the environment of a stdio server. The SDK of the server
// cannot change this, so the test uses the fixture and not an interop
// server.
#[test]
fn stdio_server_gets_only_the_environment_of_ncp_and_its_entry() {
    let home = Home::new("server-env").unset("NO_PROXY");
    home.configure(&json!({"fx": {"command": FIXTURE, "args": ["modern"],
        "env": {"TOKEN": "${USED}", "GREETING": "hello"}}}));
    let run = home.run_with_stdin(
        &["secret", "set", "USED", "--credential-store", "file"],
        "used-value",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    home.store_in_file("secret/UNUSED", "unused-value");

    let run = home.run(&["tool", "call", "fx", "env-names"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let stdout = run.stdout();
    // macOS CoreFoundation adds this name to each process that loads it.
    // It holds the text encoding of the user, not a value of ncp.
    let names: Vec<&str> = text_of(&stdout)
        .lines()
        .filter(|name| *name != "__CF_USER_TEXT_ENCODING")
        .collect();
    assert_eq!(
        names,
        [
            "GREETING",
            "HOME",
            "TOKEN",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME"
        ]
    );
    let token = home.run(&["tool", "call", "fx", "env", "name=TOKEN"]);
    assert_eq!(text_of(&token.stdout()), "used-value");
}

#[test]
fn native_store_comes_before_the_file_and_list_shows_both_places() {
    let home = Home::new("native-secret").with_fake_keychain();
    home.configure(&env_server());
    let set = |args: &[&str], value: &str| {
        let run = home.run_with_stdin(args, value);
        assert_eq!(run.code(), 0, "{}", run.describe());
        run
    };
    set(
        &[
            "secret",
            "set",
            "FIXTURE_TOKEN",
            "--credential-store",
            "file",
        ],
        "file\n",
    );
    let run = set(&["secret", "set", "FIXTURE_TOKEN"], "native\n");
    assert!(
        run.stderr()
            .iter()
            .any(|line| line.get("warning").is_some()),
        "{}",
        run.describe()
    );
    home.store_in_file("secret/UNUSED", "x");
    assert_eq!(text_of(&env_value(&home).stdout()), "native");
    let list = home.run(&["secret", "list"]);
    assert_eq!(list.code(), 0, "{}", list.describe());
    assert_eq!(
        list.stdout(),
        json!({"secrets": [
            {"name": "FIXTURE_TOKEN", "destination": null, "credentialStores": ["native", "file"],
                "used": true, "servers": ["fx"]},
            {"name": "UNUSED", "destination": null, "credentialStores": ["file"], "used": false,
                "servers": []}
        ]})
    );
    let calls = std::fs::read_to_string(home.root.join("keychain/calls.log")).unwrap();
    assert!(
        !calls.contains("native"),
        "a value is in an argument: {calls}"
    );
    let run = home.run(&["secret", "delete", "FIXTURE_TOKEN"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout(),
        json!({"name": "FIXTURE_TOKEN", "file": null,
            "deleted": [{"destination": null, "credentialStores": ["native", "file"]}]})
    );
    let run = home.run(&["secret", "delete", "FIXTURE_TOKEN"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["hints"][0]["command"],
        "ncp secret list",
        "{}",
        run.describe()
    );
}

#[test]
fn secret_set_rejects_a_bad_name_and_an_empty_value() {
    let home = Home::new("secret-bad");
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}}));
    let run = home.run_with_stdin(&["secret", "set", "A-B", "--credential-store", "file"], "x");
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "The word for `<NAME>` is not a valid secret name"
    );
    let run = home.run_with_stdin(&["secret", "set", "A", "--credential-store", "file"], "\n");
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(run.error()["message"], "The value of `A` is empty");
}

#[test]
fn secret_set_and_delete_do_not_show_a_word_that_is_not_a_secret_name() {
    let home = Home::new("secret-word-not-shown");
    for word in ["sk-live-abc", "API_KEY=sk-live-abc"] {
        for args in [
            ["secret", "set", word, "--credential-store", "file"].as_slice(),
            ["secret", "delete", word].as_slice(),
        ] {
            for format in ["json", "text"] {
                let args = [&["--output-format", format], args].concat();
                let run = home.run_with_stdin(&args, "x");
                assert_eq!(run.code(), 2, "{}", run.describe());
                assert!(!run.stderr_text().contains("sk-live"), "{}", run.describe());
            }
        }
    }
    let run = home.run(&["secret", "delete", "sk-live-abc"]);
    assert_eq!(
        run.error()["message"],
        "The word for `<NAME>` is not a valid secret name"
    );
    assert_eq!(
        run.hints(),
        ["Use letters, digits and `_`, and do not start with a digit"]
    );
}

#[test]
fn secret_set_stops_when_a_pipe_gives_no_value_in_the_time_limit() {
    let home = Home::new("secret-wait");
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}}));
    let mut child = Command::new(NCP)
        .args([
            "--output-format",
            "json",
            "--timeout",
            "1",
            "secret",
            "set",
            "A",
            "--credential-store",
            "file",
        ])
        .env_clear()
        .envs(home.env.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The pipe stays open and gives nothing, as a writer that hangs.
    let _writer = child.stdin.take();
    let started = std::time::Instant::now();
    let run = Run(child.wait_with_output().unwrap());
    assert_eq!(run.code(), 3, "{}", run.describe());
    // The exit does not wait for the read that is still open.
    assert!(started.elapsed() < std::time::Duration::from_millis(2500));
    assert_eq!(run.error()["message"], "ncp got no value of `A` in 1 s");
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_bearer_token_goes_in_a_static_header() {
    let fixture = serve_http_with(Mode::Modern, Some("t0ken")).await.unwrap();
    let home = Home::new("static-header");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "headers": {"Authorization": "Bearer ${WEB_TOKEN}"}}}));
    let run = home.run_with_stdin(
        &["secret", "set", "WEB_TOKEN", "--credential-store", "file"],
        "t0ken",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

// The origin of a fixture URL, as `ncp` writes it in a store key.
fn origin_of(url: &str) -> String {
    url::Url::parse(url).unwrap().origin().ascii_serialization()
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_header_value_goes_only_to_the_origin_of_its_key() {
    let fixture = serve_http_with(Mode::Modern, Some("t0ken")).await.unwrap();
    let web = origin_of(&fixture.url);
    // The same server under another host name is another origin.
    let other_url = fixture.url.replace("127.0.0.1", "localhost");
    let other = origin_of(&other_url);
    let home = Home::new("origin-binding").with_fake_keychain();
    let header = json!({"Authorization": "Bearer ${K}"});
    home.configure(&json!({
        "web": {"type": "http", "url": fixture.url, "headers": header},
        "other": {"type": "http", "url": other_url, "headers": header}}));
    let set = |args: &[&str]| {
        let args: Vec<&str> = ["secret", "set", "K", "--credential-store", "file"]
            .iter()
            .chain(args)
            .copied()
            .collect();
        home.run_with_stdin(&args, "t0ken")
    };

    let run = set(&[]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The servers use `${K}` for more than one destination:"
    );
    let data = error["data"].to_string();
    assert!(data.contains(&web) && data.contains(&other), "{data}");
    assert_eq!(
        run.hints(),
        ["To store the value for one server, run `ncp secret set K --server <SERVER>`"]
    );

    let run = set(&["--server", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout(),
        json!({"name": "K", "credentialStore": "file", "destination": web, "servers": ["web"]})
    );
    assert_eq!(home.run(&["tool", "list", "web"]).code(), 0);
    let run = home.run(&["tool", "list", "other"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        format!(
            "The variable `K` is not set, and no credential store has a value for `{other}`. \
             ncp sent nothing to the server `other`."
        )
    );
    assert_eq!(error["destination"], other.as_str());
    assert_eq!(
        run.hints(),
        [
            "If the URL is correct, run `ncp secret set K --server other` to store the value",
            "To see the stored items and their destinations, run `ncp secret list`"
        ]
    );

    assert_eq!(set(&["--server", "other"]).code(), 0);
    let list = home.run(&["secret", "list"]);
    let rows: Vec<(Value, Value)> = list.stdout()["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["destination"].clone(), row["servers"].clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (json!(web), json!(["web"])),
            (json!(other), json!(["other"]))
        ]
    );

    let run = home.run(&["secret", "delete", "K"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "ncp deleted nothing, because the credential stores have items of `K` for more than one destination:"
    );
    assert_eq!(error["data"], json!([web, other]));
    let run = home.run(&["secret", "delete", "K", "--server", "other"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout(),
        json!({"name": "K", "file": home.config_path().display().to_string(),
            "deleted": [{"destination": other, "credentialStores": ["file"]}]})
    );

    // After a URL change, no entry uses the old item.
    home.configure(&json!({"web": {"type": "http", "url": other_url, "headers": header}}));
    let run = home.run(&["secret", "delete", "K", "--unused"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["deleted"][0]["destination"], web.as_str());
    let run = home.run(&["secret", "delete", "K", "--all"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "No credential store has an item of `K`"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_stored_header_value_gives_the_secret_hint_before_the_login_hint() {
    let fixture = serve_http_with(Mode::Modern, Some("t0ken")).await.unwrap();
    let home = Home::new("old-key").with_fake_keychain();
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "headers": {"Authorization": "Bearer ${K}"}}}));
    let run = home.run_with_stdin(&["secret", "set", "K", "--credential-store", "file"], "old");
    assert_eq!(run.code(), 0, "{}", run.describe());
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "The server `web` needs a login or more scopes"
    );
    assert_eq!(
        run.hints(),
        [
            "If the value of `K` changed, run `ncp secret set K --server web` to store the new value",
            "To log in, run `ncp auth login web`"
        ]
    );
    // `ncp` does not store a value from the environment, so only the login hint
    // shows.
    let home = home.set("K", "old");
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(run.error()["hints"][0]["command"], "ncp auth login web");
}

#[test]
fn secret_set_with_no_entry_tells_the_user_to_add_it_first() {
    let home = Home::new("set-no-entry");
    let run = home.run_with_stdin(&["secret", "set", "A", "--credential-store", "file"], "v");
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "No entry names `${A}` in `env`, `headers` or `oauth.clientSecret`"
    );
    assert_eq!(
        run.hints(),
        ["To store the value, add an entry that names `${A}` first. Then run the command again."]
    );
}

#[test]
fn one_entry_with_two_destinations_for_a_name_needs_two_names() {
    let home = Home::new("two-fields");
    home.configure(&json!({"acme": {"type": "http", "url": "https://mcp.acme.example/mcp",
        "headers": {"X": "${S}"},
        "oauth": {"clientId": "c", "clientSecret": "${S}", "issuer": "https://login.acme.example"}}}));
    let run = home.run_with_stdin(
        &[
            "secret",
            "set",
            "S",
            "--server",
            "acme",
            "--credential-store",
            "file",
        ],
        "v",
    );
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The server `acme` names `${S}` for more than one destination:"
    );
    assert_eq!(error["data"].as_array().unwrap().len(), 2, "{error}");
    assert_eq!(run.hints(), ["Use one name for each field"]);
}

#[test]
fn secret_delete_unused_needs_a_valid_file_and_an_unused_item() {
    let home = Home::new("delete-unused");
    home.store_in_file("secret/A", "v");
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}, "bad": {"type": "x"}}));
    let run = home.run(&["secret", "delete", "A", "--unused"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        format!(
            "The entry of the server `bad` in `{}` is not valid. ncp cannot know which items it uses.",
            home.config_path().display()
        )
    );
    assert_eq!(error["server"], "bad");
    assert_eq!(
        error["causes"],
        json!(["The type `x` is not `stdio`, `http` or `sse`"])
    );
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}}));
    let run = home.run(&["secret", "delete", "A", "--unused"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(run.error()["message"], "No stored item of `A` is unused");
}

#[test]
fn secret_delete_with_a_locked_native_store_needs_a_flag() {
    let home = Home::new("delete-locked").with_fake_keychain();
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}}));
    home.store_in_file("secret/A", "v");
    std::fs::write(home.root.join("keychain/fail"), "36").unwrap();
    let run = home.run(&["secret", "delete", "A"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "ncp cannot list the items in the native store. ncp deleted nothing."
    );
    assert_eq!(error["causes"][0], "The credential store denied access");
    assert!(
        error["causes"][1]
            .as_str()
            .unwrap()
            .contains("exited with code 36"),
        "{error}"
    );
    assert_eq!(
        run.hints(),
        [
            "The native store can have an item of `A` for another destination. To delete only \
          the item of one server, run `ncp secret delete A --server <SERVER>`."
        ]
    );
    // Each item in the file is in use, and the native store cannot list.
    let run = home.run(&["secret", "delete", "A", "--unused"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    // --all removes what it can reach, with one warning for the native store.
    let run = home.run(&["secret", "delete", "A", "--all"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(warnings(&run).len(), 1, "{}", run.describe());
    assert_eq!(
        run.stdout()["deleted"],
        json!([{"destination": null, "credentialStores": ["file"]}])
    );
}

#[test]
fn stored_value_needs_a_literal_origin_and_an_environment_value_does_not() {
    let home = Home::new("literal-origin").set("PORT", "1");
    home.configure(
        &json!({"web": {"type": "http", "url": "http://127.0.0.1:${PORT}/mcp",
        "headers": {"Authorization": "Bearer ${K}"}}}),
    );
    let run = home.run_with_stdin(&["secret", "set", "K", "--credential-store", "file"], "v");
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "The server `web` names `${K}`, and ncp sends a stored value only to a literal origin"
    );
    home.store_in_file("secret/http://127.0.0.1:1/K", "v");
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "The variable `K` of the server `web` is not set, and ncp sends a stored value only to \
         a literal origin"
    );
    // The cause shows the URL as the file writes it.
    let text = run.error_text();
    assert!(text.contains("${PORT}"), "{text}");
}

#[test]
fn client_secret_is_stored_for_the_origin_of_the_issuer() {
    let home = Home::new("issuer-key").with_fake_keychain();
    home.configure(&json!({
        "acme": {"type": "http", "url": "https://mcp.acme.example/mcp",
            "oauth": {"clientId": "c", "clientSecret": "${S}",
                "issuer": "https://login.acme.example/tenant"}},
        "x": {"type": "http", "url": "https://mcp.acme.example/mcp",
            "headers": {"X": "${S}"}}}));
    let run = home.run_with_stdin(
        &[
            "secret",
            "set",
            "S",
            "--server",
            "acme",
            "--credential-store",
            "file",
        ],
        "s3cr3t",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["destination"], "https://login.acme.example");
    // A header at the origin of the MCP server cannot read it.
    let run = home.run(&["tool", "list", "x"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(run.error()["destination"], "https://mcp.acme.example");
}

#[test]
fn a_bad_reference_and_an_expanded_scheme_do_not_show_their_text() {
    let home = Home::new("bad-reference").set("MCP_URL", "sk-live-scheme://h.test/mcp");
    home.configure(&json!({
        "typo": {"type": "http", "url": "https://example.com/mcp",
            "headers": {"Authorization": "Bearer ${sk-live-abc123}"}},
        "scheme": {"type": "http", "url": "${MCP_URL}"}
    }));
    let run = home.run(&["server", "list"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let invalid = &run.stdout()["invalid"];
    assert_eq!(invalid[0]["error"], "The field `url` is not valid");
    assert_eq!(
        invalid[0]["causes"],
        json!(["The URL scheme is not `https` or `http`"])
    );
    assert_eq!(
        invalid[1]["causes"],
        json!(["The reference is not a variable name"])
    );
    for args in [&["server", "list"][..], &["tool", "list", "typo"][..]] {
        for format in ["json", "text"] {
            let args: Vec<&str> = ["--output-format", format]
                .into_iter()
                .chain(args.iter().copied())
                .collect();
            let run = home.run(&args);
            let all = format!("{}{}", run.stdout_text(), run.stderr_text());
            assert!(!all.contains("sk-live"), "{all}");
        }
    }
    let run = home.run(&["tool", "list", "typo"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert!(
        run.hints().contains(
            &"ncp supports only `${NAME}` and `${env:NAME}`. Use one of these forms.".to_string()
        ),
        "{}",
        run.describe()
    );
}

#[test]
fn server_list_reads_no_store() {
    let home = Home::new("list-no-store").with_fake_keychain();
    home.configure(&env_server());
    let run = home.run(&["server", "list"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(!home.root.join("keychain/calls.log").exists());
}

#[test]
fn keeps_the_protocol_version_in_a_private_cache_file() {
    let home = Home::new("version-cache");
    home.configure(&json!({"fx": stdio("legacy")}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    let path = home.root.join("cache/ncp/protocol-versions.json");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let cache: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(cache["servers"]["fx"]["version"], json!("2025-11-25"));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
}

#[test]
fn ignores_a_version_cache_file_that_does_not_load() {
    let home = Home::new("version-cache-broken");
    home.configure(&json!({"fx": stdio("modern")}));
    let path = home.root.join("cache/ncp/protocol-versions.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "not json").unwrap();
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("2026-07-28")
    );
}

#[test]
fn request_timeout_exits_with_3_and_names_the_option() {
    let home = Home::new("timeout");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "wait", "ms=30000", "--timeout", "1"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    assert!(run.stdout_is_empty());
    let error = run.error();
    assert_eq!(error["code"], "protocol");
    assert!(common::hints(&error)[0].as_str().contains("--timeout"));
}

#[test]
fn server_that_cannot_start_exits_with_3() {
    let home = Home::new("no-start");
    home.configure(&json!({"fx": {"command": "/nonexistent/ncp-server"}}));
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    assert_eq!(run.error()["server"], "fx");
}

#[test]
fn usage_error_from_the_parser_is_clap_text_or_a_json_error_on_request() {
    let home = Home::new("parse-error");
    let run = home.run_with_default_format(&["tool", "frob"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert!(
        run.stderr_text()
            .starts_with("error: unrecognized subcommand 'frob'"),
        "{}",
        run.describe()
    );
    let run = home.run_with_default_format(&["--output-format=json", "tool", "frob"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(error["code"], "usage");
    assert_eq!(error["message"], "The command line is not valid");
    assert_eq!(error["causes"], json!(["unrecognized subcommand 'frob'"]));
    assert_eq!(
        error["hints"].as_array().unwrap().last(),
        Some(&json!({"message": "To see the commands, run `ncp --help`",
            "command": "ncp --help"}))
    );
    let run = home.run(&["servr", "list"]);
    assert_eq!(
        run.hints()[0],
        "Did you mean `secret` or `server`?",
        "{}",
        run.describe()
    );
    let run = home.run(&["--version"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_a_tool_of_an_http_server() {
    let fixture = serve_http(Mode::Modern).await.unwrap();
    let home = Home::new("http");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "headers": {"X-Org": "acme"}}}));
    let run = home.run(&["tool", "call", "web", "header", "name=x-org"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "acme");
}

#[tokio::test(flavor = "multi_thread")]
async fn http_server_that_needs_a_login_exits_with_4() {
    let fixture = serve_http_with(Mode::Modern, Some("t0ken")).await.unwrap();
    let home = Home::new("http-401");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(run.error()["code"], "auth");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "headers": {"Authorization": "Bearer t0ken"}}}));
    assert_eq!(home.run(&["tool", "list", "web"]).code(), 0);
}

#[test]
fn needs_home_or_xdg_directories() {
    let run = Run(Command::new(NCP)
        .args(["server", "list"])
        .env_clear()
        .output()
        .unwrap());
    assert_eq!(run.code(), 3, "{}", run.describe());
    assert!(Path::new(NCP).exists());
}

#[test]
fn expanded_values_never_go_to_output_or_to_the_era_cache() {
    let home = Home::new("no-leak").set("TOKEN", "supersecret");
    home.configure(&json!({"fx": {"command": FIXTURE, "args": ["modern", "${TOKEN}"]}}));
    let list = home.run(&["server", "list"]);
    assert_eq!(
        list.stdout()["servers"][0]["target"],
        format!("{FIXTURE} modern '${{TOKEN}}'")
    );
    assert_eq!(home.run(&["server", "show", "fx"]).code(), 0);
    let cache =
        std::fs::read_to_string(home.root.join("cache/ncp/protocol-versions.json")).unwrap();
    assert!(cache.contains("${TOKEN}"), "{cache}");
    assert!(!cache.contains("supersecret"), "{cache}");
}

#[test]
fn server_stderr_lines_become_json_lines_in_a_pipe() {
    let home = Home::new("server-log");
    home.configure(&json!({"fx": {"command": "/bin/sh",
        "args": ["-c", format!("echo 'starting up' >&2; exec {FIXTURE} modern")]}}));
    let run = home.run(&["tool", "call", "fx", "echo", "text=x"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        run.stderr()
            .contains(&json!({"serverLog": {"server": "fx", "message": "starting up"}})),
        "{}",
        run.describe()
    );
}

#[test]
fn unknown_tool_with_no_check_is_a_usage_error() {
    let home = Home::new("unknown-no-check");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "nope", "--no-validate"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The server `fx` refused the call of the tool `nope`"
    );
    assert_eq!(error["hints"][0]["command"], "ncp tool list fx");
}

#[test]
fn sse_entry_is_a_usage_error_that_names_the_file() {
    let home = Home::new("sse");
    home.configure(&json!({"old": {"type": "sse", "url": "https://example.com/sse"}}));
    let run = home.run(&["tool", "list", "old"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let message = run.error()["message"].as_str().unwrap().to_string();
    assert!(
        message.starts_with("The server `old` has the type `sse` in `")
            && message.contains("mcp.json"),
        "{message}"
    );
}

#[test]
fn era_cache_that_cannot_be_written_gives_a_warning_only() {
    let home = Home::new("cache-read-only");
    home.configure(&json!({"fx": stdio("modern")}));
    let cache = home.root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o500)).unwrap();
    let run = home.run(&["tool", "call", "fx", "echo", "text=x"]);
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        run.stderr()
            .iter()
            .any(|line| line.get("warning").is_some()),
        "{}",
        run.describe()
    );
}

#[test]
fn a_word_that_is_not_utf8_gives_a_usage_error_and_not_a_crash() {
    use std::os::unix::ffi::OsStrExt as _;
    let home = Home::new("non-utf8-word");
    let output = home
        .command(std::path::Path::new(NCP))
        .args(["--output-format", "json"])
        .arg(std::ffi::OsStr::from_bytes(b"\xff"))
        .output()
        .unwrap();
    let run = Run(output);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(run.error()["message"], "The command line is not valid");
    let output = home
        .command(std::path::Path::new(NCP))
        .arg(std::ffi::OsStr::from_bytes(b"\xff"))
        .output()
        .unwrap();
    let run = Run(output);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert!(
        run.stderr_text().starts_with("error: "),
        "{}",
        run.describe()
    );
}

#[test]
fn no_command_gives_the_help_command_as_a_hint() {
    let home = Home::new("no-command");
    let run = home.run(&[]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error(),
        json!({"code": "usage", "exit": 2, "message": "The command line has no command",
            "data": [], "causes": [],
            "hints": [{"message": "To see the commands, run `ncp --help`",
                "command": "ncp --help"}]})
    );
    let run = home.run(&["tool"]);
    assert_eq!(
        run.error()["message"],
        "The command `ncp tool` has no subcommand"
    );
}

#[test]
fn server_stderr_that_is_not_utf8_does_not_stop_the_server() {
    let home = Home::new("server-log-bytes");
    home.configure(&json!({"fx": {"command": "/bin/sh", "args": ["-c",
        format!("printf 'x\\377y\\n' >&2; sleep 0.2; echo second >&2; exec {FIXTURE} modern")]}}));
    let run = home.run(&["tool", "call", "fx", "echo", "text=x"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let logs: Vec<Value> = run
        .stderr()
        .into_iter()
        .filter_map(|line| line.get("serverLog").map(|log| log["message"].clone()))
        .collect();
    assert_eq!(logs, [json!("x\u{fffd}y"), json!("second")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_show_the_configured_command_and_url_and_not_expanded_values() {
    let home = Home::new("no-leak-errors")
        .set("MYCMD", "/nonexistent/secret-cmd")
        .set("APIKEY", "SECRETKEY123");
    home.configure(&json!({
        "cmd": {"command": "${MYCMD}"},
        "web": {"type": "http", "url": "http://127.0.0.1:9/mcp?key=${APIKEY}"}
    }));
    for server in ["cmd", "web"] {
        let run = home.run(&["tool", "list", server]);
        assert_eq!(run.code(), 3, "{}", run.describe());
        let text = String::from_utf8_lossy(&run.0.stderr).into_owned();
        assert!(
            !text.contains("secret-cmd") && !text.contains("SECRETKEY123"),
            "{text}"
        );
    }
}

#[test]
fn long_server_log_lines_are_cut_between_characters() {
    let home = Home::new("server-log-long");
    home.configure(&json!({"fx": {"command": "/bin/sh", "args": ["-c", format!(
        "{{ head -c 65535 /dev/zero | tr '\\0' a; printf '\\303\\251\\n'; \
           head -c 65536 /dev/zero | tr '\\0' b; printf '\\n'; \
           printf 'del \\177 c1 \\302\\233\\n'; }} >&2; exec {FIXTURE} modern")]}}));
    let run = home.run(&["tool", "call", "fx", "echo", "text=x"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let logs: Vec<String> = run
        .stderr()
        .into_iter()
        .filter_map(|line| line["serverLog"]["message"].as_str().map(str::to_string))
        .collect();
    assert_eq!(logs.len(), 4, "{logs:?}");
    assert_eq!(logs[0], "a".repeat(65535));
    assert_eq!(logs[1], "é");
    assert_eq!(logs[2], "b".repeat(65536));
    assert_eq!(logs[3], "del \u{7f} c1 \u{9b}");
    let raw = String::from_utf8_lossy(&run.0.stderr).into_owned();
    assert!(raw.contains("del \\u007f c1 \\u009b"), "{raw}");
}

fn warnings(run: &Run) -> Vec<String> {
    run.stderr()
        .into_iter()
        .filter_map(|line| line["warning"]["message"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn secret_set_warns_when_another_place_wins() {
    let home = Home::new("copy-warnings")
        .with_fake_keychain()
        .set("SHADOWED", "env");
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}", "B": "${SHADOWED}"}}}));
    let run = home.run_with_stdin(&["secret", "set", "A"], "native");
    assert_eq!(warnings(&run), Vec::<String>::new(), "{}", run.describe());
    let run = home.run_with_stdin(
        &["secret", "set", "A", "--credential-store", "file"],
        "file",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    let warning = &run.warnings()[0];
    assert_eq!(
        warning["message"],
        "The native store also has an item of `A` for stdio servers. ncp reads the native \
         store first and does not use the new value."
    );
    assert_eq!(
        common::hints(warning),
        [
            "To delete the items of this destination, run `ncp secret delete A --server s`. \
          Then store the value again."
        ]
    );
    let run = home.run_with_stdin(
        &["secret", "set", "SHADOWED", "--credential-store", "file"],
        "x",
    );
    assert_eq!(
        run.warnings()[0]["message"],
        "The variable `SHADOWED` is also set in the environment. ncp uses the value of the \
         environment first.",
        "{}",
        run.describe()
    );
}

#[test]
fn secret_commands_work_with_no_native_store_and_no_noise() {
    let home = Home::new("file-only");
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}}));
    let run = home.run_with_stdin(&["secret", "set", "A", "--credential-store", "file"], "x");
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(warnings(&run), Vec::<String>::new());
    let list = home.run(&["secret", "list"]);
    assert_eq!(warnings(&list), Vec::<String>::new());
    assert_eq!(
        list.stdout()["secrets"][0]["credentialStores"],
        json!(["file"])
    );
    let run = home.run(&["secret", "delete", "TYPO"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        "No credential store has an item of `TYPO`"
    );
}

#[test]
fn secret_list_works_with_a_configuration_that_does_not_load() {
    let home = Home::new("list-bad-config");
    let path = home.config_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{").unwrap();
    home.store_in_file("secret/A", "x");
    let run = home.run(&["secret", "list"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["secrets"][0]["used"], false);
    assert_eq!(warnings(&run).len(), 1, "{}", run.describe());
}

#[test]
fn name_used_only_in_args_is_not_used_and_names_the_rule() {
    let home = Home::new("args-only");
    home.configure(&json!({"fx": {"command": FIXTURE, "args": ["${ARG_ONLY}"]}}));
    let run = home.run_with_stdin(
        &["secret", "set", "ARG_ONLY", "--credential-store", "file"],
        "modern",
    );
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.hints(),
        ["To set the variable, run `export ARG_ONLY=<value>`. Then run the command again."]
    );
    home.store_in_file("secret/ARG_ONLY", "modern");
    let list = home.run(&["secret", "list"]);
    assert_eq!(list.stdout()["secrets"][0]["used"], false);
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let hint = run.hints()[0].clone();
    assert!(
        hint.contains("only into `env`, `headers` and `oauth.clientSecret`"),
        "{hint}"
    );
}

#[test]
fn copy_check_of_a_slow_native_store_stops_at_its_limit_and_leaves_no_program() {
    let home = Home::new("slow-copy-check").with_fake_keychain();
    home.configure(&json!({"s": {"command": "s", "env": {"A": "${A}"}}}));
    std::fs::write(home.root.join("keychain/delay"), "20000").unwrap();
    let start = std::time::Instant::now();
    let run = home.run_with_stdin(&["secret", "set", "A", "--credential-store", "file"], "x");
    let elapsed = start.elapsed();
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(elapsed < std::time::Duration::from_secs(8), "{elapsed:?}");
    let warning = &run.warnings()[0];
    assert_eq!(
        warning["message"],
        "ncp cannot check the native store for a copy of `A`"
    );
    let cause = warning["causes"][0].as_str().unwrap_or_default();
    assert!(
        cause.starts_with("The credential store gave no answer in"),
        "{cause}"
    );
    // The value is stored, so no command fits.
    assert_eq!(common::hints(warning), Vec::<String>::new());
    assert!(notes(&run, "hint").is_empty(), "{}", run.describe());
    let program = home.root.join("keychain/security").display().to_string();
    let found = Command::new("pgrep")
        .args(["-f", &program])
        .output()
        .unwrap();
    assert!(found.stdout.is_empty(), "a security program still runs");
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_server_through_a_remote_proxy_gives_the_no_proxy_hint() {
    let fixture = serve_http(Mode::Modern).await.unwrap();
    let home = Home::new("remote-proxy")
        .unset("NO_PROXY")
        .set("HTTP_PROXY", "http://proxy.invalid:3128");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let hint = run.hints().pop().unwrap_or_default();
    assert!(
        hint.contains("`http://proxy.invalid:3128/` from `HTTP_PROXY`")
            && hint.contains("run `export NO_PROXY=localhost,127.0.0.1,::1`"),
        "{hint}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_go_through_the_proxy_unless_no_proxy_names_the_host() {
    let fixture = serve_http(Mode::Modern).await.unwrap();
    let proxy = ncp_testkit::serve_test_proxy().await.unwrap();
    let home = Home::new("local-proxy")
        .unset("NO_PROXY")
        .set("HTTP_PROXY", &proxy.url());
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let lines = proxy.request_lines();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with(&format!("POST {}", fixture.url))),
        "{lines:?}"
    );
    let home = home.set("NO_PROXY", "127.0.0.1");
    assert_eq!(home.run(&["tool", "list", "web"]).code(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_https_server_works_through_the_tunnel_of_a_proxy() {
    let fixture = ncp_testkit::serve_https(Mode::Modern).await.unwrap();
    let proxy = ncp_testkit::serve_test_proxy().await.unwrap();
    let home = Home::new("proxy-tunnel")
        .unset("NO_PROXY")
        .set("HTTPS_PROXY", &proxy.url())
        .set("SSL_CERT_FILE", ncp_testkit::TEST_CA);
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let lines = proxy.request_lines();
    assert!(
        lines.contains(&common::connect_line(&fixture.url)),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn https_server_works_with_the_roots_in_ssl_cert_file() {
    let fixture = ncp_testkit::serve_https(Mode::Modern).await.unwrap();
    let home = Home::new("cert-file").set("SSL_CERT_FILE", ncp_testkit::TEST_CA);
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn https_server_with_an_unknown_ca_fails_without_ssl_cert_file() {
    let fixture = ncp_testkit::serve_https(Mode::Modern).await.unwrap();
    let home = Home::new("no-cert-file");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn ssl_cert_file_without_the_root_of_the_server_fails_with_a_hint() {
    let fixture = ncp_testkit::serve_https(Mode::Modern).await.unwrap();
    let home = Home::new("other-cert-file").set("SSL_CERT_FILE", ncp_testkit::OTHER_CA);
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let hint = run.hints()[0].clone();
    assert!(
        hint.contains("SSL_CERT_FILE") && hint.contains("each root"),
        "{}",
        run.describe()
    );
}

// On Linux the system store reads `SSL_CERT_DIR`, so a root there is a
// system root. The file of `SSL_CERT_FILE` replaces it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn ssl_cert_file_replaces_the_system_roots_on_linux() {
    let fixture = ncp_testkit::serve_https(Mode::Modern).await.unwrap();
    let home = Home::new("cert-file-replaces");
    let system = home.root.join("system-roots");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::copy(ncp_testkit::TEST_CA, system.join("ca.pem")).unwrap();
    let home = home.set("SSL_CERT_DIR", &system.display().to_string());
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let trusted = home.run(&["tool", "list", "web"]);
    assert_eq!(trusted.code(), 0, "{}", trusted.describe());
    let home = home.set("SSL_CERT_FILE", ncp_testkit::OTHER_CA);
    let replaced = home.run(&["tool", "list", "web"]);
    assert_eq!(replaced.code(), 3, "{}", replaced.describe());
}

#[test]
fn unreadable_ssl_cert_file_gives_a_local_error_that_names_the_variable() {
    let home = Home::new("bad-cert-file");
    let missing = home.root.join("missing.pem").display().to_string();
    let home = home.set("SSL_CERT_FILE", &missing);
    home.configure(&json!({"web": {"type": "http", "url": "https://127.0.0.1:9/mcp"}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let message = run.error()["message"].as_str().unwrap().to_string();
    assert!(
        message.contains("SSL_CERT_FILE") && message.contains(&missing),
        "{message}"
    );
}

// The JSON Lines on stderr with the kind as their key, for example
// `debug`.
fn notes(run: &Run, kind: &str) -> Vec<Value> {
    run.stderr()
        .into_iter()
        .filter_map(|line| line.get(kind).cloned())
        .collect()
}

#[test]
fn verbose_output_names_the_source_of_each_value_and_never_the_value() {
    let home = Home::new("verbose-sources").set("FIXTURE_TOKEN", "s3cret-value");
    home.configure(&env_server());
    let run = home.run(&["-v", "tool", "call", "fx", "env", "name=TOKEN"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let messages: Vec<String> = notes(&run, "debug")
        .iter()
        .map(|note| note["message"].as_str().unwrap().to_string())
        .collect();
    assert!(
        messages.contains(&"FIXTURE_TOKEN from the environment".to_string()),
        "{messages:?}"
    );
    assert!(
        messages.contains(&"no cached protocol version: probe with server/discover".to_string()),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message == "saved the protocol version: 2026-07-28 (server/discover)"),
        "{messages:?}"
    );
    assert!(!String::from_utf8_lossy(&run.0.stderr).contains("s3cret-value"));
    let run = home.run(&["tool", "list", "fx"]);
    assert!(notes(&run, "debug").is_empty(), "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn verbose_output_names_the_proxy_route_and_a_stored_value_source() {
    let fixture = serve_http_with(Mode::Modern, Some("t0ken")).await.unwrap();
    let home = Home::new("verbose-route")
        .unset("NO_PROXY")
        .set("HTTP_PROXY", "http://proxy.invalid:3128")
        .set("NO_PROXY", "127.0.0.1");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "headers": {"Authorization": "Bearer ${WEB_TOKEN}"}}}));
    let set = &["secret", "set", "WEB_TOKEN", "--credential-store", "file"];
    assert_eq!(home.run_with_stdin(set, "t0ken").code(), 0);
    let run = home.run(&["-v", "tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let messages: Vec<String> = notes(&run, "debug")
        .iter()
        .map(|note| note["message"].as_str().unwrap().to_string())
        .collect();
    let origin = url::Url::parse(&fixture.url)
        .unwrap()
        .origin()
        .ascii_serialization();
    assert!(
        messages.contains(&format!("WEB_TOKEN from the credential file, for {origin}")),
        "{messages:?}"
    );
    let route = format!(
        "route to {}: direct, because NO_PROXY matches the host",
        fixture.url
    );
    assert!(messages.contains(&route), "{messages:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn trace_output_shows_messages_and_requests_with_secrets_hidden() {
    let fixture = serve_http_with(Mode::Modern, Some("t0ken")).await.unwrap();
    let home = Home::new("trace")
        .set("WEB_TOKEN", "t0ken")
        .set("API_KEY", "k3y");
    // A value from ${NAME} is a secret. A literal value shows as it is.
    let url = format!("{}?api_key=${{API_KEY}}&page=2", fixture.url);
    home.configure(&json!({"web": {"type": "http", "url": url,
        "headers": {"Authorization": "Bearer ${WEB_TOKEN}", "X-Org": "acme"}}}));
    let run = home.run(&["-vv", "tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(
        !stderr.contains("t0ken") && !stderr.contains("k3y"),
        "{stderr}"
    );
    let traces = notes(&run, "trace");
    assert!(
        traces
            .iter()
            .any(|trace| trace["sent"]["method"] == "tools/list"),
        "{stderr}"
    );
    assert!(
        traces
            .iter()
            .any(|trace| trace["received"]["result"]["tools"].is_array()),
        "{stderr}"
    );
    let request = traces
        .iter()
        .find_map(|trace| trace.get("http"))
        .unwrap_or_else(|| panic!("no HTTP trace: {stderr}"));
    assert_eq!(request["method"], "POST");
    assert!(
        request["url"]
            .as_str()
            .unwrap()
            .ends_with("?api_key=${API_KEY}&page=2"),
        "{request}"
    );
    assert_eq!(request["headers"]["authorization"], "****");
    assert_eq!(request["headers"]["x-org"], "acme");
}

#[tokio::test(flavor = "multi_thread")]
async fn timings_show_cpu_and_network_steps_after_the_run() {
    let fixture = serve_http(Mode::Modern).await.unwrap();
    let home = Home::new("timings");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["--timings", "tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let lines = run.stderr();
    let timings = &lines.last().unwrap()["timings"];
    for step in ["totalMs", "cpuMs", "configMs", "connectMs"] {
        assert!(timings[step].is_number(), "{step}: {timings}");
    }
    assert!(
        timings.get("dnsMs").is_none(),
        "an IP address needs no DNS: {timings}"
    );
    assert!(
        timings["responseMs"].as_array().unwrap().len() >= 2,
        "the handshake and tools/list: {timings}"
    );
    let failed = home.run(&["--timings", "tool", "list", "nothing"]);
    assert_eq!(failed.code(), 2);
    assert!(failed.stderr().last().unwrap()["timings"]["totalMs"].is_number());
}

async fn oauth_fixture(
    settings: AuthSettings,
) -> (
    ncp_testkit::auth_server::AuthServer,
    ncp_testkit::HttpFixture,
) {
    let auth = ncp_testkit::auth_server::serve_auth(settings)
        .await
        .unwrap();
    let fixture = ncp_testkit::serve_http_with_oauth(Mode::Modern, &auth, None)
        .await
        .unwrap();
    (auth, fixture)
}

fn oauth_home(test: &str, url: &str) -> Home {
    let home = Home::new(test).set("NCP_TEST_BROWSER", "follow");
    home.configure(&json!({"web": {"type": "http", "url": url}}));
    home
}

const LOGIN_TO_FILE: [&str; 5] = ["auth", "login", "web", "--credential-store", "file"];

#[tokio::test(flavor = "multi_thread")]
async fn login_with_browser_registers_a_client_and_keeps_tokens_and_client() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("login", &fixture.url);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let out = run.stdout();
    assert_eq!(out["server"], "web");
    assert_eq!(out["issuer"], auth.issuer());
    assert_eq!(out["credentialStore"], "file");
    let record = auth.record();
    assert_eq!(
        (record.register_calls, record.code_grants),
        (1, 1),
        "{record:?}"
    );
    assert_eq!(
        record.authorize_resource.as_deref(),
        Some(fixture.url.as_str())
    );
    assert_eq!(record.token_resource.as_deref(), Some(fixture.url.as_str()));
    let login = run
        .stderr()
        .into_iter()
        .find_map(|line| line.get("login").cloned())
        .unwrap();
    assert!(
        login["url"]
            .as_str()
            .unwrap()
            .contains("code_challenge_method=S256")
    );
    let file = std::fs::read_to_string(home.root.join("state/ncp/credentials.json")).unwrap();
    assert!(
        file.contains("oauth/web/tokens") && file.contains("oauth/web/client"),
        "{file}"
    );
    let again = home.run(&LOGIN_TO_FILE);
    assert_eq!(again.code(), 0, "{}", again.describe());
    assert_eq!(
        auth.record().register_calls,
        1,
        "the stored client is used again"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_uses_the_configured_client_id_and_registers_nothing() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    auth.add_client("pre-1", None);
    let home = oauth_home("login-pre", &fixture.url);
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "oauth": {"clientId": "pre-1"}}}));
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let record = auth.record();
    assert_eq!(record.register_calls, 0);
    assert_eq!(record.token_client_id.as_deref(), Some("pre-1"));
}

fn credential_file(home: &Home) -> String {
    std::fs::read_to_string(home.root.join("state/ncp/credentials.json")).unwrap()
}

fn debug_messages(run: &Run) -> Vec<String> {
    notes(run, "debug")
        .iter()
        .filter_map(|note| note["message"].as_str().map(String::from))
        .collect()
}

const VERBOSE_LOGIN_TO_FILE: [&str; 6] =
    ["-v", "auth", "login", "web", "--credential-store", "file"];

#[tokio::test(flavor = "multi_thread")]
async fn uses_the_metadata_document_url_as_client_id_when_the_server_supports_it() {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        metadata_documents: MetadataDocuments::Supported,
        ..AuthSettings::default()
    })
    .await;
    let home = oauth_home("login-cimd", &fixture.url);
    let run = home.run(&VERBOSE_LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let record = auth.record();
    assert_eq!(
        (record.register_calls, record.code_grants),
        (0, 1),
        "{record:?}"
    );
    let url = ncp::cli::auth::CLIENT_METADATA_URL;
    assert_eq!(record.token_client_id.as_deref(), Some(url));
    assert_eq!(record.token_secret, None);
    let file = credential_file(&home);
    assert!(
        file.contains("oauth/web/tokens") && !file.contains("oauth/web/client"),
        "{file}"
    );
    assert!(
        debug_messages(&run).contains(&format!(
            "the login uses the client metadata document {url}"
        )),
        "{}",
        run.describe()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn registers_dynamically_when_the_server_has_no_metadata_document_support() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("login-no-cimd", &fixture.url).set(
        "NCP_TEST_CLIENT_METADATA_URL",
        "https://client.test/ncp.json",
    );
    let run = home.run(&VERBOSE_LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let record = auth.record();
    assert_eq!(record.register_calls, 1, "{record:?}");
    let client_id = record.token_client_id.unwrap();
    assert!(client_id.starts_with("client-"), "{client_id}");
    assert!(credential_file(&home).contains("oauth/web/client"));
    assert!(
        debug_messages(&run)
            .iter()
            .any(|message| message.starts_with(&format!("registered the client {client_id}"))),
        "{}",
        run.describe()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn preregistered_client_id_comes_before_the_metadata_document() {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        metadata_documents: MetadataDocuments::Supported,
        ..AuthSettings::default()
    })
    .await;
    auth.add_client("pre-1", None);
    let home = oauth_home("login-pre-cimd", &fixture.url);
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "oauth": {"clientId": "pre-1"}}}));
    let run = home.run(&VERBOSE_LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let record = auth.record();
    assert_eq!(record.register_calls, 0);
    assert_eq!(record.token_client_id.as_deref(), Some("pre-1"));
    assert!(
        debug_messages(&run).contains(&"the login uses oauth.clientId of the entry".into()),
        "{}",
        run.describe()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn refreshes_a_metadata_document_client_with_no_secret() {
    // The first login registers a client with a secret. Its client item
    // stays after the login with the metadata document.
    let (auth, fixture) = oauth_fixture(AuthSettings {
        registration: Registration::WithSecret,
        ..AuthSettings::default()
    })
    .await;
    let url = "https://client.test/ncp/client-metadata.json";
    let home = oauth_home("refresh-cimd", &fixture.url).set("NCP_TEST_CLIENT_METADATA_URL", url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    assert!(auth.record().token_secret.is_some());
    auth.settings(|settings| settings.metadata_documents = MetadataDocuments::Supported);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let record = auth.record();
    assert_eq!(record.token_client_id.as_deref(), Some(url));
    assert_eq!(
        record.token_secret, None,
        "the code exchange sends no secret"
    );
    assert!(credential_file(&home).contains("oauth/web/client"));
    expire_stored_tokens(&file_store(&home));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let record = auth.record();
    assert!(record.refresh_grants >= 1, "{record:?}");
    assert_eq!(record.token_client_id.as_deref(), Some(url));
    assert_eq!((record.token_secret, record.token_basic), (None, false));
}

// A server with no Dynamic Client Registration and a client with a
// secret that the user registered there.
async fn pre_registered(
    test: &str,
    oauth: impl FnOnce(&str) -> Value,
) -> (
    ncp_testkit::auth_server::AuthServer,
    ncp_testkit::HttpFixture,
    Home,
) {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        registration: Registration::Closed,
        service_documentation: Some("https://as.test/register-a-client".into()),
        ..AuthSettings::default()
    })
    .await;
    auth.add_client("pre-2", Some("s3cr3t-value"));
    let home = oauth_home(test, &fixture.url).set("PRE_SECRET", "s3cr3t-value");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "oauth": oauth(&auth.issuer())}}));
    (auth, fixture, home)
}

#[tokio::test(flavor = "multi_thread")]
async fn login_and_refresh_send_the_configured_client_secret_to_its_issuer() {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        registration: Registration::Closed,
        ..AuthSettings::default()
    })
    .await;
    auth.add_client("pre-2", Some("s3cr3t-value"));
    let home = oauth_home("login-secret", &fixture.url).set("PRE_SECRET", "s3cr3t-value");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url,
        "oauth": {"clientId": "pre-2", "clientSecret": "${PRE_SECRET}", "issuer": auth.issuer()}}}));
    let run = home.run(&["-vv", "auth", "login", "web", "--credential-store", "file"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(!run.describe().contains("s3cr3t-value"));
    let record = auth.record();
    assert_eq!(record.register_calls, 0);
    assert_eq!(record.token_client_id.as_deref(), Some("pre-2"));
    assert!(record.token_basic, "HTTP Basic is the default method");
    expire_stored_tokens(&file_store(&home));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(auth.record().refresh_grants >= 1, "{:?}", auth.record());
    assert!(auth.record().token_basic);
}

#[tokio::test(flavor = "multi_thread")]
async fn login_stops_before_the_browser_when_the_server_names_another_issuer() {
    let (auth, _fixture, home) = pre_registered("login-other-issuer", |_| {
        json!({"clientId": "pre-2", "clientSecret": "${PRE_SECRET}",
            "issuer": "https://as.example"})
    })
    .await;
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("stopped the login"), "{message}");
    assert!(message.contains(&auth.issuer()) && message.contains("https://as.example"));
    assert!(
        message.contains("did not send the client secret"),
        "{message}"
    );
    let hints = common::hints(&error);
    assert!(
        hints[0].contains("https://as.test/register-a-client"),
        "{hints:?}"
    );
    assert!(
        hints[1].contains("tell the owner of the server"),
        "{hints:?}"
    );
    let record = auth.record();
    assert_eq!((record.authorize_calls, record.code_grants), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn login_with_no_registration_and_no_client_names_the_registration_page() {
    let (_auth, _fixture, home) = pre_registered("login-no-dcr", |_| json!({})).await;
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    let hint = common::hints(&error)[0].clone();
    assert!(hint.contains("https://as.test/register-a-client"), "{hint}");
    assert!(hint.contains("`clientSecret`"), "{hint}");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_with_a_client_secret_and_no_issuer_names_the_issuer_of_the_server() {
    let (auth, _fixture, home) = pre_registered(
        "login-no-issuer",
        |_| json!({"clientId": "pre-2", "clientSecret": "s3cr3t-value"}),
    )
    .await;
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 2, "{}", run.describe());
    let hint = run.hints()[0].clone();
    assert!(hint.contains(&auth.issuer()), "{hint}");
    assert!(!run.describe().contains("s3cr3t-value"));
    assert_eq!(auth.record().authorize_calls, 0);
    let other = home.run(&["tool", "list", "web"]);
    assert_eq!(other.code(), 2, "{}", other.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_stops_and_keeps_the_tokens_when_the_issuer_changes() {
    let (auth, _fixture, home) = pre_registered(
        "refresh-other-issuer",
        |issuer| json!({"clientId": "pre-2", "clientSecret": "${PRE_SECRET}", "issuer": issuer}),
    )
    .await;
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    expire_stored_tokens(&file_store(&home));
    auth.settings(|settings| settings.issuer_path = "/b".into());
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert!(
        run.error()["message"]
            .as_str()
            .unwrap()
            .contains("did not send the client secret")
    );
    assert_eq!(auth.record().refresh_grants, 0);
    let file = std::fs::read_to_string(home.root.join("state/ncp/credentials.json")).unwrap();
    assert!(file.contains("oauth/web/tokens"), "the tokens stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_registers_again_when_the_issuer_changes() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("login-issuer", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    auth.settings(|settings| settings.issuer_path = "/b".into());
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(auth.record().register_calls, 2);
    assert_eq!(run.stdout()["issuer"], auth.issuer());
}

#[tokio::test(flavor = "multi_thread")]
async fn login_rejects_a_redirect_with_a_wrong_issuer() {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        callback_iss: ncp_testkit::auth_server::CallbackIss::Wrong,
        ..AuthSettings::default()
    })
    .await;
    let home = oauth_home("login-iss", &fixture.url);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(auth.record().code_grants, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn login_reports_a_refusal_of_the_authorization_server() {
    let (_auth, fixture) = oauth_fixture(AuthSettings {
        decision: ncp_testkit::auth_server::Decision::Deny,
        ..AuthSettings::default()
    })
    .await;
    let home = oauth_home("login-deny", &fixture.url);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    assert_eq!(error["message"], "The login to the server `web` failed");
    assert!(
        error["causes"][0]
            .as_str()
            .unwrap()
            .contains("`access_denied`"),
        "{}",
        run.describe()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_with_no_browser_reads_the_pasted_redirect_url() {
    use std::io::{BufRead as _, Write as _};
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = Home::new("login-paste");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let mut child = Command::new(NCP)
        .args([
            "--output-format",
            "json",
            "auth",
            "login",
            "web",
            "--no-browser",
            "--credential-store",
            "file",
        ])
        .env_clear()
        .envs(home.env.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = std::io::BufReader::new(child.stderr.take().unwrap());
    let url = loop {
        let mut line = String::new();
        assert_ne!(stderr.read_line(&mut line).unwrap(), 0, "no login URL");
        let value: Value = serde_json::from_str(&line).unwrap();
        if let Some(url) = value["login"]["url"].as_str() {
            break url.to_string();
        }
    };
    let browser = ncp::client::http::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let answer = browser.get(&url).send().await.unwrap();
    let location = answer.headers()["location"].to_str().unwrap().to_string();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{location}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(auth.record().code_grants, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_shows_the_login_with_no_token_and_logout_removes_the_tokens() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("logout", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    let run = home.run(&["auth", "status"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let row = &run.stdout()["servers"][0];
    assert_eq!(row["name"], "web");
    assert_eq!(row["loggedIn"], true);
    assert_eq!(row["issuer"], auth.issuer());
    assert!(row["expiresAt"].as_str().unwrap().ends_with('Z'), "{row}");
    assert!(
        !run.0.stdout.windows(3).any(|w| w == b"at-"),
        "a token shows"
    );
    let run = home.run(&["auth", "logout", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout(),
        json!({"server": "web", "credentialStores": ["file"]})
    );
    let row = &home.run(&["auth", "status", "web"]).stdout()["servers"][0];
    assert_eq!(row["loggedIn"], false);
    let file = std::fs::read_to_string(home.root.join("state/ncp/credentials.json")).unwrap();
    assert!(
        file.contains("oauth/web/client"),
        "logout keeps the client: {file}"
    );
}

#[test]
fn trace_of_a_failed_request_hides_values_in_the_url() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let home = Home::new("trace-error").set("PATH_KEY", "s3cret-path");
    home.configure(&json!({"web": {"type": "http",
        "url": format!("http://127.0.0.1:{port}/mcp/${{PATH_KEY}}?api_key=${{PATH_KEY}}")}}));
    let run = home.run(&["-vv", "tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(
        notes(&run, "trace")
            .iter()
            .any(|trace| trace.get("http").is_some()),
        "{stderr}"
    );
    assert!(!stderr.contains("s3cret-path"), "{stderr}");
}

#[test]
fn stdio_server_works_with_a_bad_ssl_cert_file() {
    let home = Home::new("stdio-cert").set("SSL_CERT_FILE", "/nonexistent/ca.pem");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_list_sends_the_stored_token_after_a_login() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("token-use", &fixture.url);
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    // The test has no native store, so a login can go only to the file.
    assert_eq!(
        run.error()["hints"],
        json!([{"message": "To store the tokens in the credential file, run \
            `ncp auth login web --credential-store file`"}])
    );
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(run.stdout()["tools"].is_array());
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_token_is_refreshed_with_no_user_action_and_kept() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("refresh", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    expire_stored_tokens(&file_store(&home));
    let before = std::fs::read_to_string(home.root.join("state/ncp/credentials.json")).unwrap();
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(auth.record().refresh_grants >= 1, "{:?}", auth.record());
    let after = std::fs::read_to_string(home.root.join("state/ncp/credentials.json")).unwrap();
    assert_ne!(before, after, "the new tokens go back to the file");
}

fn file_store(home: &Home) -> ncp::store::FileStore {
    ncp::store::FileStore::new(home.root.join("state/ncp/credentials.json"))
}

/// The fake native store of `Home::with_fake_keychain`.
fn native_store(home: &Home) -> ncp::store::SecurityStore {
    ncp::store::SecurityStore::with_program(home.root.join("keychain/security"))
}

fn change_stored_tokens(store: &dyn ncp::store::CredentialStore, change: impl FnOnce(&mut Value)) {
    let key = ncp::credential::CredentialKey::from_account("oauth/web/tokens").unwrap();
    let secret = store.load(&key).unwrap().unwrap();
    let mut tokens: Value = serde_json::from_str(secret.expose()).unwrap();
    change(&mut tokens);
    let secret = ncp::credential::Secret::new(tokens.to_string());
    store.save(&key, &secret).unwrap();
}

/// Moves the receipt of the stored tokens back by their lifetime, as if the
/// login was that long ago. rmcp then refreshes them before the next request.
fn expire_stored_tokens(store: &dyn ncp::store::CredentialStore) {
    change_stored_tokens(store, |tokens| {
        let lifetime = tokens["token_response"]["expires_in"].as_u64().unwrap();
        let received = tokens["token_received_at"].as_u64().unwrap();
        tokens["token_received_at"] = json!(received - lifetime);
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_token_for_another_server_url_is_not_sent() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("binding-url", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    change_stored_tokens(&file_store(&home), |tokens| {
        tokens["ncp_binding"]["resource"] = json!("https://other.example/mcp");
    });
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("did not send the stored token"),
        "{message}"
    );
    // A stored URL can hold an old secret, so it does not show.
    assert!(!run.stderr_text().contains("other.example"), "{message}");
    assert_eq!(error["hints"][0]["command"], "ncp auth login web");
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_token_with_no_binding_is_not_sent_until_a_new_login() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("binding-missing", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    change_stored_tokens(&file_store(&home), |tokens| {
        tokens.as_object_mut().unwrap().remove("ncp_binding");
    });
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert!(
        run.error()["message"]
            .as_str()
            .unwrap()
            .contains("did not send")
    );
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_refresh_asks_for_a_new_login() {
    let (_auth, fixture) = oauth_fixture(AuthSettings {
        reject_refresh: true,
        ..AuthSettings::default()
    })
    .await;
    let home = oauth_home("refresh-rejected", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    expire_stored_tokens(&file_store(&home));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(run.error()["hints"][0]["command"], "ncp auth login web");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_after_insufficient_scope_asks_for_the_old_and_the_new_scopes() {
    step_up_keeps_the_scopes("step-up", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_scopes_of_a_403_stay_with_tokens_in_the_native_store() {
    step_up_keeps_the_scopes("step-up-native", true).await;
}

// A call gets a 403 for a new scope. Then a login follows, then the call
// again. The tokens are in the file or in the native store.
async fn step_up_keeps_the_scopes(name: &str, native: bool) {
    let auth = ncp_testkit::auth_server::serve_auth(AuthSettings {
        scopes_supported: vec!["a".into()],
        granted_extra: vec!["x".into()],
        ..AuthSettings::default()
    })
    .await
    .unwrap();
    let step_up = ncp_testkit::StepUp {
        tool: "echo".into(),
        scope: "b".into(),
    };
    let fixture = ncp_testkit::serve_http_with_oauth(Mode::Modern, &auth, Some(step_up))
        .await
        .unwrap();
    let home = oauth_home(name, &fixture.url);
    let (home, login): (Home, &[&str]) = if native {
        (home.with_fake_keychain(), &["auth", "login", "web"])
    } else {
        (home, &LOGIN_TO_FILE)
    };
    assert_eq!(home.run(login).code(), 0);
    let call = ["tool", "call", "web", "echo", "text=hi"];
    let run = home.run(&call);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The server `web` needs the scopes `b` for `tools/call`"
    );
    assert_eq!(error["hints"][0]["command"], "ncp auth login web");
    let run = home.run(login);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let scope = auth.record().authorize_scope.unwrap();
    // The last request and the scope of the 403, not the granted extra.
    assert_eq!(scope, "a b");
    let run = home.run(&call);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

// The scope that a login asks for, with the settings of the server.
async fn first_login_scope(name: &str, settings: AuthSettings) -> Option<String> {
    let (auth, fixture) = oauth_fixture(settings).await;
    let home = oauth_home(name, &fixture.url);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    auth.record().authorize_scope
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_asks_for_the_scope_of_the_challenge_before_the_resource_metadata() {
    let settings = AuthSettings {
        challenge_scope: Some("c".into()),
        ..AuthSettings::default()
    };
    let scope = first_login_scope("challenge-scope", settings).await;
    assert_eq!(scope.as_deref(), Some("c"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_sends_no_scope_when_the_resource_metadata_names_none() {
    let settings = AuthSettings {
        resource_scopes: false,
        ..AuthSettings::default()
    };
    assert_eq!(first_login_scope("no-scope", settings).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_keeps_the_last_request_only_for_the_same_server() {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        scopes_supported: vec!["a".into()],
        ..AuthSettings::default()
    })
    .await;
    let home = oauth_home("last-request", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    change_stored_tokens(&file_store(&home), |tokens| {
        tokens["ncp_requested_scopes"] = json!(["a", "z"]);
    });
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    assert_eq!(auth.record().authorize_scope.unwrap(), "a z");
    change_stored_tokens(&file_store(&home), |tokens| {
        tokens["ncp_requested_scopes"] = json!(["y"]);
        tokens["ncp_binding"]["issuer"] = json!("https://other.test");
    });
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    assert_eq!(auth.record().authorize_scope.unwrap(), "a");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_login_asks_for_the_same_scopes_and_not_for_the_granted_extra() {
    let (auth, fixture) = oauth_fixture(AuthSettings {
        scopes_supported: vec!["a".into()],
        granted_extra: vec!["x".into(), "y".into()],
        ..AuthSettings::default()
    })
    .await;
    let home = oauth_home("second-login", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    let first = auth.record().authorize_scope.unwrap();
    assert_eq!(first, "a");
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(auth.record().authorize_scope.unwrap(), first);
}

#[tokio::test(flavor = "multi_thread")]
async fn trace_of_a_login_and_a_call_shows_no_token_code_or_verifier() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("login-trace", &fixture.url);
    let login = home.run(&["-vv", "auth", "login", "web", "--credential-store", "file"]);
    assert_eq!(login.code(), 0, "{}", login.describe());
    let call = home.run(&["-vv", "tool", "list", "web"]);
    assert_eq!(call.code(), 0, "{}", call.describe());
    for run in [&login, &call] {
        let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
        assert!(
            stderr.contains("/token"),
            "the token request shows: {stderr}"
        );
        for secret in [
            "\"at-",
            "\"rt-",
            "code=code-",
            "code_verifier=",
            "Bearer at-",
        ] {
            let shown = stderr
                .lines()
                .filter(|line| line.contains(secret) && !line.contains("code_verifier=****"))
                .count();
            assert_eq!(shown, 0, "{secret} shows: {stderr}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_discovery_goes_through_the_proxy() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let proxy = ncp_testkit::serve_test_proxy().await.unwrap();
    let home = oauth_home("login-proxy", &fixture.url)
        .unset("NO_PROXY")
        .set("HTTP_PROXY", &proxy.url());
    let run = home.run(&LOGIN_TO_FILE);
    assert_ne!(run.code(), 0, "{}", run.describe());
    let lines = proxy.request_lines();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with(&format!("GET {}", fixture.url))),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn request_that_needs_a_login_after_an_open_handshake_uses_the_stored_login() {
    let auth = ncp_testkit::auth_server::serve_auth(AuthSettings::default())
        .await
        .unwrap();
    let fixture = ncp_testkit::serve_http_with_oauth_after_handshake(Mode::Legacy, &auth)
        .await
        .unwrap();
    // With a native store, the login can go there: the hint names no place.
    let home = oauth_home("open-handshake", &fixture.url).with_fake_keychain();
    let call = ["tool", "call", "web", "echo", "text=hi"];
    let run = home.run(&call);
    assert_eq!(run.code(), 4, "{}", run.describe());
    assert_eq!(
        run.error()["hints"],
        json!([{"message": "To log in, run `ncp auth login web`", "command": "ncp auth login web"}])
    );
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    let run = home.run(&call);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "hi");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_ignores_idle_connections_and_redirects_of_another_login() {
    use std::io::{BufRead as _, Write as _};
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = Home::new("login-forged");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let mut child = Command::new(NCP)
        .args(["--output-format", "json"])
        .args(LOGIN_TO_FILE)
        .env_clear()
        .envs(home.env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = std::io::BufReader::new(child.stderr.take().unwrap());
    let url = loop {
        let mut line = String::new();
        assert_ne!(stderr.read_line(&mut line).unwrap(), 0, "no login URL");
        let value: Value = serde_json::from_str(&line).unwrap();
        if let Some(url) = value["login"]["url"].as_str() {
            break url.to_string();
        }
    };
    let browser = ncp::client::http::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let answer = browser.get(&url).send().await.unwrap();
    let location = answer.headers()["location"].to_str().unwrap().to_string();
    let callback = url::Url::parse(&location).unwrap();
    let origin = format!("127.0.0.1:{}", callback.port().unwrap());
    // A connection that sends nothing, and a redirect of another login.
    let _idle = std::net::TcpStream::connect(&origin).unwrap();
    let mut forged = std::net::TcpStream::connect(&origin).unwrap();
    write!(
        forged,
        "GET /callback?error=access_denied&state=other HTTP/1.1\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    std::io::BufReader::new(forged)
        .read_line(&mut answer)
        .unwrap();
    assert!(answer.contains("400"), "{answer}");
    let real = browser.get(&location).send().await.unwrap();
    assert_eq!(real.status(), 200);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(auth.record().code_grants, 1);
}

fn keychain_calls(home: &Home) -> String {
    std::fs::read_to_string(home.root.join("keychain/calls.log")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn server_with_no_login_never_opens_the_native_store() {
    let fixture = serve_http(Mode::Modern).await.unwrap();
    let home = Home::new("no-store-open").with_fake_keychain();
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(keychain_calls(&home), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_to_the_native_store_and_refresh_write_back_there() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("native-login", &fixture.url).with_fake_keychain();
    let run = home.run(&["auth", "login", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["credentialStore"], "native");
    expire_stored_tokens(&native_store(&home));
    let items = || std::fs::read_to_string(home.root.join("keychain/items.json")).unwrap();
    let before = items();
    assert!(before.contains("oauth/web/tokens") && before.contains("oauth/web/client"));
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(auth.record().refresh_grants >= 1);
    assert_ne!(items(), before, "the refresh writes the native item");
    assert!(!home.root.join("state/ncp/credentials.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn native_store_that_cannot_answer_gives_its_reason_and_not_a_login_hint() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("native-locked", &fixture.url).with_fake_keychain();
    assert_eq!(home.run(&["auth", "login", "web"]).code(), 0);
    std::fs::write(home.root.join("keychain/fail"), "36").unwrap();
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 4, "{}", run.describe());
    let error = run.error();
    assert!(
        error["hints"]
            .as_array()
            .unwrap()
            .iter()
            .all(
                |hint| hint.get("command") != Some(&json!("ncp auth login web"))
                    && hint["message"] != "ncp auth login web"
            ),
        "{error}"
    );
    assert!(
        !error["message"].as_str().unwrap().contains("needs a login"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_to_the_file_removes_old_native_tokens_and_calls_use_the_file() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("login-move", &fixture.url).with_fake_keychain();
    assert_eq!(home.run(&["auth", "login", "web"]).code(), 0);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let items = std::fs::read_to_string(home.root.join("keychain/items.json")).unwrap();
    assert!(!items.contains("oauth/web/tokens"), "{items}");
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_in_the_file_work_when_the_native_store_cannot_answer() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("native-down-file", &fixture.url).with_fake_keychain();
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    std::fs::write(home.root.join("keychain/fail"), "36").unwrap();
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let run = home.run(&["auth", "status", "web"]);
    assert_eq!(
        run.stdout()["servers"][0]["loggedIn"],
        true,
        "{}",
        run.describe()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_that_gets_no_redirect_stops_at_the_time_limit() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = Home::new("login-timeout");
    home.configure(&json!({"web": {"type": "http", "url": fixture.url}}));
    let started = std::time::Instant::now();
    let run = home.run(&[
        "--timeout",
        "1",
        "auth",
        "login",
        "web",
        "--credential-store",
        "file",
    ]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(
        run.error()["hints"],
        json!([{"message": "To wait longer, run the command again with `--timeout <SECONDS>`"}])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_to_a_server_that_names_no_authorization_server_is_an_error() {
    let fixture = serve_http(Mode::Modern).await.unwrap();
    let home = oauth_home("login-no-as", &fixture.url);
    let run = home.run(&LOGIN_TO_FILE);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let message = run.error()["message"].as_str().unwrap().to_string();
    assert!(
        message.contains("names no authorization server"),
        "{message}"
    );
    assert!(!home.root.join("state/ncp/credentials.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_calls_refresh_the_tokens_one_at_a_time() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("parallel-refresh", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    expire_stored_tokens(&file_store(&home));
    let runs: Vec<Run> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| home.run(&["tool", "list", "web"])))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    for run in &runs {
        assert_eq!(run.code(), 0, "{}", run.describe());
    }
    assert!(auth.record().refresh_grants >= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_that_cannot_write_the_credential_file_is_a_local_error() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("refresh-file-fails", &fixture.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    expire_stored_tokens(&file_store(&home));
    let dir = home.root.join("state/ncp");
    let mode =
        |bits| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(bits)).unwrap();
    mode(0o500);
    let run = home.run(&["tool", "list", "web"]);
    mode(0o700);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let error = run.error();
    assert_eq!(error["hints"], json!([]), "{error}");
    assert!(
        !error["message"].as_str().unwrap().contains("local:"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn trace_of_a_login_hides_a_value_in_the_server_url() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = Home::new("login-url-value")
        .set("NCP_TEST_BROWSER", "follow")
        .set("URL_KEY", "s3cret-key");
    home.configure(&json!({"web": {"type": "http",
        "url": format!("{}?k=${{URL_KEY}}", fixture.url)}}));
    let run = home.run(&["-vv", "auth", "login", "web", "--credential-store", "file"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(!stderr.contains("s3cret-key"), "{stderr}");
}

#[test]
fn output_is_text_in_a_pipe_and_json_only_on_request() {
    let home = Home::new("output-format");
    home.configure(&json!({"fx": stdio("modern")}));
    for text in [
        home.run_with_default_format(&["server", "list"]),
        home.run(&["--output-format", "text", "server", "list"]),
    ] {
        assert_eq!(text.code(), 0, "{}", text.describe());
        assert!(text.stdout_text().starts_with("fx"), "{}", text.describe());
    }
    let run = home.run_with_default_format(&["tool", "list", "nothing"]);
    assert!(
        run.stderr_text().starts_with("error: "),
        "{}",
        run.describe()
    );
    let json = home.run(&["server", "list", "--output-format", "json"]);
    assert_eq!(json.stdout()["servers"][0]["name"], "fx");
    assert!(
        !json.stdout_text().trim_end().contains('\n'),
        "{}",
        json.describe()
    );
}

#[test]
fn quiet_hides_warnings_and_hints_but_not_errors() {
    let home = Home::new("quiet");
    home.configure(&json!({"fx": {"command": FIXTURE, "args": ["modern"], "disabled": true}}));
    let loud = home.run(&["server", "list"]);
    assert!(!loud.stderr().is_empty(), "{}", loud.describe());
    let quiet = home.run(&["-q", "server", "list"]);
    assert_eq!(quiet.code(), 0);
    assert!(quiet.stderr().is_empty(), "{}", quiet.describe());
    let failed = home.run(&["-q", "tool", "list", "nothing"]);
    assert_eq!(failed.code(), 2);
    assert_eq!(failed.error()["code"], "usage");
    let conflict = home.run(&["-q", "-v", "server", "list"]);
    assert_eq!(conflict.code(), 2);
    assert_eq!(conflict.hints().len(), 1, "{}", conflict.describe());
}

#[test]
fn config_file_option_reads_that_file_and_a_missing_one_is_a_usage_error() {
    let home = Home::new("config-file");
    let path = home.root.join("other.json");
    std::fs::write(
        &path,
        json!({"mcpServers": {"other": stdio("modern")}}).to_string(),
    )
    .unwrap();
    let run = home.run(&["--config-file", path.to_str().unwrap(), "server", "list"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["servers"][0]["name"], "other");
    let missing = home.root.join("missing.json");
    let run = home.run(&["--config-file", missing.to_str().unwrap(), "server", "list"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["message"],
        format!(
            "The configuration file `{}` does not exist",
            missing.display()
        )
    );
}

#[test]
fn tool_call_sends_a_value_with_an_at_sign_as_text_and_reads_no_file() {
    let home = Home::new("at-sign-args");
    home.configure(&json!({"fx": stdio("modern")}));
    let file = home.root.join("text.txt");
    std::fs::write(&file, "from a file").unwrap();
    let arg = format!("text=@{}", file.display());
    let run = home.run(&["tool", "call", "fx", "echo", &arg]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), format!("@{}", file.display()));
    let run = home.run(&["tool", "call", "fx", "echo", "text=@acme/pkg"]);
    assert_eq!(text_of(&run.stdout()), "@acme/pkg");
}

#[test]
fn unknown_names_get_the_nearest_known_name() {
    let home = Home::new("near-names");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "list", "fz"]);
    assert_eq!(run.code(), 2);
    assert_eq!(run.error()["hints"][0]["message"], "Did you mean `fx`?");
    let run = home.run(&["tool", "show", "fx", "ech"]);
    assert_eq!(run.code(), 2);
    assert_eq!(run.error()["hints"][0]["message"], "Did you mean `echo`?");
}

#[test]
fn resource_list_gives_resources_and_templates() {
    let home = Home::new("resource-list");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["resource", "list", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let out = run.stdout();
    assert_eq!(out["server"], "fx");
    assert_eq!(out["resources"][0]["uri"], "fixture://greeting");
    assert_eq!(
        out["resourceTemplates"][0]["uriTemplate"],
        "fixture://echo/{text}"
    );
}

#[test]
fn resource_read_gives_raw_contents_in_a_pipe_and_json_on_request() {
    let home = Home::new("resource-read");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["resource", "read", "fx", "fixture://echo/x"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["contents"][0]["text"], "x");
    let raw = ["resource", "read", "fx"];
    let run = home.run_with_default_format(&[&raw[..], &["fixture://greeting"]].concat());
    assert_eq!(run.0.stdout, b"hello\n");
    let run = home.run_with_default_format(&[&raw[..], &["fixture://logo"]].concat());
    assert_eq!(run.0.stdout, b"\x89PNG\r\n\x1a\n");
    let run = home.run(&["resource", "read", "fx", "fixture://none"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(
        run.error()["hints"],
        json!([{"message": "To see the resources of the server, run `ncp resource list fx`",
            "command": "ncp resource list fx"}])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_of_native_tokens_works_when_the_state_dir_is_read_only() {
    let (auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("native-read-only-state", &fixture.url).with_fake_keychain();
    assert_eq!(home.run(&["auth", "login", "web"]).code(), 0);
    expire_stored_tokens(&native_store(&home));
    let dir = home.root.join("state/ncp");
    let _ = std::fs::remove_file(dir.join("oauth-web.lock"));
    let mode =
        |bits| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(bits)).unwrap();
    mode(0o500);
    let run = home.run(&["tool", "list", "web"]);
    mode(0o700);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(auth.record().refresh_grants >= 1);
}

#[test]
fn prompt_list_and_get_use_the_prompt_arguments() {
    let home = Home::new("prompts");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["prompt", "list", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout()["prompts"][0]["name"], "greet");
    let run = home.run(&["prompt", "get", "fx", "greet", "name=Ada"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(
        run.stdout()["messages"][0]["content"]["text"],
        "Hello, Ada!"
    );
    let run = home.run(&["prompt", "get", "fx", "greet"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert_eq!(run.error()["hints"][0]["command"], "ncp prompt list fx");
    let run = home.run(&["prompt", "get", "fx", "greet", "name:=1"]);
    assert_eq!(run.code(), 2, "{}", run.describe());
}

#[test]
fn server_that_stops_at_its_start_gives_its_exit_status_and_its_log() {
    let home = Home::new("stops-at-start");
    home.configure(&json!({"fx": {"command": "/bin/sh", "args": ["-c", "echo boom >&2; exit 7"]}}));
    let run = home.run(&["tool", "list", "fx"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["message"],
        "The server `fx` stopped before the handshake completed"
    );
    assert!(
        error["causes"][0].as_str().unwrap().contains('7'),
        "{error}"
    );
    assert!(
        common::hints(&error)[0].starts_with("To see why the server stopped, run `/bin/sh"),
        "{error}"
    );
    let logs = notes(&run, "serverLog");
    assert!(
        logs.iter().any(|log| log["message"] == "boom"),
        "{}",
        run.describe()
    );
}

// A configuration whose server leaves a mark file when it starts.
fn marking_server(home: &Home) -> PathBuf {
    let mark = home.root.join("started");
    home.configure(&json!({
        "beta": {"command": "/bin/sh", "args": ["-c", format!("touch {}", mark.display())]},
        "alpha": {"type": "http", "url": "https://example.com/mcp"}
    }));
    mark
}

#[test]
fn completion_scripts_name_ncp_and_read_server_names_at_completion_time() {
    let home = Home::new("completion-scripts");
    for shell in ["bash", "zsh", "fish"] {
        let run = home.run(&["generate-shell-completion", shell]);
        assert_eq!(run.code(), 0, "{}", run.describe());
        let script = String::from_utf8_lossy(&run.0.stdout).to_string();
        assert!(script.contains("ncp __complete-servers"), "{shell}");
        // zsh runs the command in one function, and names the function at
        // each place.
        let places = match shell {
            "zsh" => script.matches(":_ncp_servers'").count(),
            _ => script.matches("ncp __complete-servers").count(),
        };
        assert_eq!(
            places, 12,
            "{shell}: one place for each command with a server"
        );
    }
    assert_eq!(home.run(&["generate-shell-completion", "elvish"]).code(), 2);
}

#[test]
fn server_names_complete_from_the_configuration_and_start_no_server() {
    let home = Home::new("completion-names");
    let mark = marking_server(&home);
    let run = home.run(&["__complete-servers"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(String::from_utf8_lossy(&run.0.stdout), "alpha\nbeta\n");
    assert_eq!(String::from_utf8_lossy(&run.0.stderr), "");
    assert!(!mark.exists(), "a server started");
}

#[test]
fn bash_completion_offers_the_configured_server_names() {
    let home = Home::new("completion-bash");
    let mark = marking_server(&home);
    let bin = home.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(NCP, bin.join("ncp")).unwrap();
    let script = home.root.join("ncp.bash");
    let run = home.run(&["generate-shell-completion", "bash"]);
    std::fs::write(&script, &run.0.stdout).unwrap();
    let probe = format!(
        "source {}; COMP_WORDS=(ncp tool list ''); COMP_CWORD=3; _ncp ncp '' list; printf '%s\\n' \"${{COMPREPLY[@]}}\"",
        script.display()
    );
    let home = home.set("PATH", &format!("{}:/usr/bin:/bin", bin.display()));
    let output = Command::new("bash")
        .args(["-c", &probe])
        .env_clear()
        .envs(home.env.iter().cloned())
        .output()
        .unwrap();
    let words = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(words.lines().any(|word| word == "alpha"), "{words}");
    assert!(words.lines().any(|word| word == "beta"), "{words}");
    assert!(!mark.exists(), "a server started");
}

#[test]
fn configuration_that_does_not_parse_completes_no_names_and_says_nothing() {
    let home = Home::new("completion-broken");
    let path = home.config_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{ not json").unwrap();
    let run = home.run(&["__complete-servers"]);
    assert_eq!(run.code(), 0);
    assert!(
        run.0.stdout.is_empty() && run.0.stderr.is_empty(),
        "{}",
        run.describe()
    );
}

#[test]
fn lists_read_all_pages_of_resources_and_prompts() {
    let home = Home::new("pages");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["resource", "list", "fx"]);
    assert_eq!(
        run.stdout()["resources"].as_array().unwrap().len(),
        4,
        "{}",
        run.describe()
    );
    let run = home.run(&["prompt", "list", "fx"]);
    assert_eq!(
        run.stdout()["prompts"].as_array().unwrap().len(),
        2,
        "{}",
        run.describe()
    );
}

#[test]
fn list_with_a_repeated_cursor_stops_with_exit_3() {
    let home = Home::new("repeat-cursor");
    home.configure(&json!({"fx": stdio("repeat-cursor")}));
    let run = home.run(&["prompt", "list", "fx"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    assert!(run.error_text().contains("cursor"));
}

#[test]
fn server_with_no_resources_or_prompts_gives_empty_lists_and_a_hint() {
    let home = Home::new("tools-only");
    home.configure(&json!({"fx": stdio("tools-only")}));
    for (command, field) in [("resource", "resources"), ("prompt", "prompts")] {
        let run = home.run(&[command, "list", "fx"]);
        assert_eq!(run.code(), 0, "{}", run.describe());
        assert_eq!(run.stdout()[field], json!([]));
        assert!(!notes(&run, "hint").is_empty(), "{}", run.describe());
    }
}

#[test]
fn input_required_from_a_resource_or_a_prompt_gives_exit_5() {
    let home = Home::new("input-required-read");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["resource", "read", "fx", "fixture://ask"]);
    assert_eq!(run.code(), 5, "{}", run.describe());
    assert_eq!(run.stdout()["resultType"], "input_required");
    let run = home.run(&["prompt", "get", "fx", "ask"]);
    assert_eq!(run.code(), 5, "{}", run.describe());
}

#[test]
fn several_contents_in_a_pipe_give_the_bytes_of_each_content() {
    let home = Home::new("pair-raw");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run_with_default_format(&["resource", "read", "fx", "fixture://pair"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.0.stdout, b"one\x89PNG\r\n\x1a\n");
    assert!(run.0.stderr.is_empty(), "{}", run.describe());
    // ncp decodes all contents before it writes, so a bad blob leaves
    // stdout empty.
    let run = home.run(&[
        "--output-format",
        "text",
        "resource",
        "read",
        "fx",
        "fixture://broken",
    ]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    assert!(run.stdout_is_empty(), "{}", run.describe());
    assert!(
        run.stderr_text()
            .starts_with("error: The server `fx` sent a blob that is not base64\n"),
        "{}",
        run.describe()
    );
}

#[test]
fn stdout_on_a_tty_gives_the_text_view_and_indented_json() {
    let home = Home::new("stdout-tty").set("NCP_TEST_STDOUT_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let read = |uri: &str| home.run_with_default_format(&["resource", "read", "fx", uri]);
    let run = read("fixture://logo");
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout_text(), "[image/png, 12 bytes as base64]\n");
    assert_eq!(
        run.stderr_text(),
        "hint: To get the bytes of a blob, run the command again and send stdout to a file\n"
    );
    let run = read("fixture://pair");
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout_text(), "one[image/png, 12 bytes as base64]\n");
    assert_eq!(
        run.stderr_text(),
        "hint: To get the blobs as base64, run the command again with `--output-format json`\n"
    );
    let run = read("fixture://lines");
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(run.stdout_text(), "a\nb\n");
    assert!(run.0.stderr.is_empty(), "{}", run.describe());
    // A C1 control character can change a terminal. JSON keeps it as an
    // escape, also in the indented layout.
    let run = home.run(&["resource", "read", "fx", "fixture://echo/a\u{9b}b"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let stdout = run.stdout_text();
    assert!(stdout.starts_with("{\n  "), "{stdout}");
    assert!(stdout.contains(r#""text": "a\u009bb""#), "{stdout}");
}

#[test]
fn progress_of_a_call_goes_to_stderr_unless_quiet() {
    let home = Home::new("progress");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "progress", "text=x"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let steps = notes(&run, "progress");
    // The steps come fast: the rate limit keeps the first and the last. On
    // a busy host the steps can come slower, so the middle one can show.
    assert!((2..=3).contains(&steps.len()), "{}", run.describe());
    assert_eq!(steps[0]["progress"], 1.0);
    assert_eq!(
        steps[steps.len() - 1],
        json!({"server": "fx", "progress": 3.0, "total": 3.0, "message": "step 3"})
    );
    let quiet = home.run(&["-q", "tool", "call", "fx", "progress", "text=x"]);
    assert!(notes(&quiet, "progress").is_empty(), "{}", quiet.describe());
}

#[test]
fn fresh_tool_list_comes_from_the_cache_with_no_server_start() {
    let home = Home::new("list-cache");
    let started = home.root.join("server.pid");
    home.configure(
        &json!({"fx": {"command": FIXTURE, "args": ["cached-public"],
        "env": {"NCP_FIXTURE_PID_FILE": started.display().to_string()}}}),
    );
    let first = home.run(&["tool", "list", "fx"]);
    assert_eq!(first.code(), 0, "{}", first.describe());
    assert!(started.exists());
    let cache = home.root.join("cache/ncp/lists/fx.json");
    let mode = std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    std::fs::remove_file(&started).unwrap();
    let second = home.run(&["tool", "list", "fx"]);
    assert_eq!(second.stdout(), first.stdout());
    assert_eq!(
        notes(&second, "hint"),
        notes(&first, "hint"),
        "the same hints"
    );
    let show = home.run(&["tool", "show", "fx", "echo"]);
    assert_eq!(show.code(), 0, "{}", show.describe());
    assert!(!started.exists(), "a server started for a fresh list");
    let run = home.run(&["--no-cache", "tool", "list", "fx"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(started.exists(), "--no-cache must start the server");
}

#[test]
fn tool_list_with_no_time_to_live_is_not_cached() {
    let home = Home::new("no-list-cache");
    home.configure(&json!({"fx": stdio("modern")}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    assert!(!home.root.join("cache/ncp/lists/fx.json").exists());
}

#[test]
fn completion_never_gives_a_name_with_shell_characters() {
    let home = Home::new("complete-unsafe");
    home.configure(&json!({
        "$(touch${IFS}PWNED)": {"command": "x"},
        "ok": {"command": "x"},
        "bad_entry": {"url": "https://example.com/mcp"}
    }));
    let run = home.run(&["__complete-servers"]);
    assert_eq!(String::from_utf8_lossy(&run.0.stdout), "bad_entry\nok\n");
}

fn cached_server(home: &Home, env: &Value) {
    home.configure(&json!({"fx": {"command": FIXTURE, "args": ["cached-public"], "env": env}}));
}

#[test]
fn a_changed_entry_makes_the_cached_list_invalid() {
    let home = Home::new("cache-entry");
    cached_server(&home, &json!({"A": "1"}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    let from_cache = |run: &Run| {
        notes(run, "debug").iter().any(|note| {
            note["message"]
                .as_str()
                .unwrap_or("")
                .contains("list cache")
        })
    };
    assert!(from_cache(&home.run(&["-v", "tool", "list", "fx"])));
    cached_server(&home, &json!({"A": "2"}));
    assert!(!from_cache(&home.run(&["-v", "tool", "list", "fx"])));
}

#[test]
fn tool_call_lists_again_when_the_cached_list_does_not_have_the_tool() {
    let home = Home::new("cache-stale");
    cached_server(&home, &json!({}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    let path = home.root.join("cache/ncp/lists/fx.json");
    let mut cached: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    cached["tools"]
        .as_array_mut()
        .unwrap()
        .retain(|tool| tool["name"] != "echo");
    std::fs::write(&path, cached.to_string()).unwrap();
    let run = home.run(&["tool", "call", "fx", "echo", "text=hi"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "hi");
    let run = home.run(&["tool", "show", "fx", "echo"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
}

#[test]
fn refresh_gets_the_list_again_and_keeps_it() {
    let home = Home::new("cache-refresh");
    let started = home.root.join("server.pid");
    home.configure(
        &json!({"fx": {"command": FIXTURE, "args": ["cached-public"],
        "env": {"NCP_FIXTURE_PID_FILE": started.display().to_string()}}}),
    );
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    let cache = home.root.join("cache/ncp/lists/fx.json");
    let before = std::fs::read_to_string(&cache).unwrap();
    std::fs::remove_file(&started).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert_eq!(home.run(&["--refresh", "tool", "list", "fx"]).code(), 0);
    assert!(started.exists(), "--refresh must start the server");
    assert_ne!(std::fs::read_to_string(&cache).unwrap(), before);
    // --no-cache has priority over --refresh: `ncp` writes nothing.
    let before = std::fs::read_to_string(&cache).unwrap();
    assert_eq!(
        home.run(&["--refresh", "--no-cache", "tool", "list", "fx"])
            .code(),
        0
    );
    assert_eq!(std::fs::read_to_string(&cache).unwrap(), before);
}

#[test]
fn bash_completion_offers_the_cached_tool_names_and_no_unsafe_name() {
    let home = Home::new("completion-tools");
    cached_server(&home, &json!({}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    let path = home.root.join("cache/ncp/lists/fx.json");
    let mut cached: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut unsafe_tool = cached["tools"][0].clone();
    unsafe_tool["name"] = json!("$(touch PWNED)");
    cached["tools"].as_array_mut().unwrap().push(unsafe_tool);
    std::fs::write(&path, cached.to_string()).unwrap();
    let names = home.run(&["__complete-tools", "fx"]);
    let names = String::from_utf8_lossy(&names.0.stdout).to_string();
    assert!(names.lines().any(|name| name == "echo"), "{names}");
    assert!(!names.contains("PWNED"), "{names}");
    let bin = home.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(NCP, bin.join("ncp")).unwrap();
    let script = home.root.join("ncp.bash");
    std::fs::write(
        &script,
        home.run(&["generate-shell-completion", "bash"]).0.stdout,
    )
    .unwrap();
    let home = home.set("PATH", &format!("{}:/usr/bin:/bin", bin.display()));
    let complete = |words: &str, cword: usize| {
        let probe = format!(
            "source {}; COMP_WORDS=({words}); COMP_CWORD={cword}; _ncp ncp \"${{COMP_WORDS[$COMP_CWORD]}}\" \"${{COMP_WORDS[$COMP_CWORD-1]}}\"; printf '%s\\n' \"${{COMPREPLY[@]}}\"",
            script.display()
        );
        let output = Command::new("bash")
            .args(["-c", &probe])
            .env_clear()
            .envs(home.env.iter().cloned())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let has = |words: &str, word: &str| words.lines().any(|line| line == word);
    let words = complete("ncp tool call fx ''", 4);
    assert!(has(&words, "echo"), "{words}");
    let words = complete("ncp -v tool call fx ''", 5);
    assert!(has(&words, "echo"), "an option first: {words}");
    let words = complete("ncp tool call --output-format ''", 4);
    assert!(
        has(&words, "json") && !has(&words, "echo"),
        "an option value: {words}"
    );
    let words = complete("ncp -v tool call ''", 4);
    assert!(has(&words, "fx"), "the server after an option: {words}");
    assert!(!home.root.join("PWNED").exists());
}

#[test]
fn elicitation_of_a_modern_server_asks_on_the_tty_and_sends_the_answers() {
    let home = Home::new("elicit-modern").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    // The fields come in name order: an empty age takes the default, then
    // a name, and yes to send.
    let run = home.run_with_stdin(&["tool", "call", "fx", "elicit", "text=x"], "\nAda\ny\n");
    assert_eq!(run.code(), 0, "{}", run.describe());
    let answer: Value = serde_json::from_str(text_of(&run.stdout())).unwrap();
    assert_eq!(
        answer,
        json!({"action": "accept", "content": {"name": "Ada", "age": 30}})
    );
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(
        stderr.contains("The server fx asks: Who are you?"),
        "{stderr}"
    );
}

#[test]
fn elicitation_can_be_declined_and_with_no_tty_gives_exit_5() {
    let home = Home::new("elicit-decline").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run_with_stdin(&["tool", "call", "fx", "elicit", "text=x"], "\nAda\nn\n");
    assert_eq!(run.code(), 0, "{}", run.describe());
    let answer: Value = serde_json::from_str(text_of(&run.stdout())).unwrap();
    assert_eq!(answer, json!({"action": "decline"}));
    let home = Home::new("elicit-no-tty");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "elicit", "text=x"]);
    assert_eq!(run.code(), 5, "{}", run.describe());
}

#[test]
fn elicitation_request_of_a_legacy_server_asks_on_the_tty() {
    let home = Home::new("elicit-legacy").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("legacy")}));
    let run = home.run_with_stdin(
        &["tool", "call", "fx", "elicit-legacy", "text=x"],
        "Ada\ny\n",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    let answer: Value = serde_json::from_str(text_of(&run.stdout())).unwrap();
    assert_eq!(answer["action"], "accept");
    assert_eq!(answer["content"], json!({"name": "Ada"}));
}

#[test]
fn elicitation_lets_the_user_change_a_field_before_the_answer_goes_out() {
    let home = Home::new("elicit-change").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    // age takes the default, and name is Ada. Then field 2 changes to Grace.
    let run = home.run_with_stdin(
        &["tool", "call", "fx", "elicit", "text=x"],
        // Whole words count: "change" is not "cancel".
        "\nAda\nchange\n9\n2\nGrace\nsend\n",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    let answer: Value = serde_json::from_str(text_of(&run.stdout())).unwrap();
    assert_eq!(
        answer,
        json!({"action": "accept", "content": {"name": "Grace", "age": 30}})
    );
}

#[test]
fn elicitation_form_can_be_cancelled() {
    let home = Home::new("elicit-cancel").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run_with_stdin(&["tool", "call", "fx", "elicit", "text=x"], "\nAda\nc\n");
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), r#"{"action":"cancel"}"#);
}

#[test]
fn legacy_question_with_no_tty_gets_invalid_params() {
    let home = Home::new("elicit-legacy-no-tty");
    home.configure(&json!({"fx": stdio("legacy")}));
    let run = home.run(&["tool", "call", "fx", "elicit-legacy", "text=x"]);
    // The fixture gives the error of the client back as its own error.
    assert_eq!(run.code(), 3, "{}", run.describe());
    let error = run.error();
    assert!(
        error["causes"][0].as_str().unwrap().contains("-32602"),
        "{error}"
    );
    let run = home.run(&["tool", "call", "fx", "elicit-legacy", "text=continue"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert_eq!(text_of(&run.stdout()), "no name");
}

#[test]
fn wrong_answer_shows_server_text_with_escapes_also_with_json_output() {
    let home = Home::new("elicit-escapes").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run_with_stdin(
        &[
            "--output-format",
            "json",
            "tool",
            "call",
            "fx",
            "elicit-choice",
            "text=x",
        ],
        "blue\nr\ns\n",
    );
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(!run.0.stderr.contains(&0x1b), "{}", run.describe());
    assert!(!run.0.stderr.contains(&0x07), "{}", run.describe());
    let answer: Value = serde_json::from_str(text_of(&run.stdout())).unwrap();
    assert_eq!(answer["content"], json!({"color": "r"}));
}

#[test]
fn url_question_warns_about_a_punycode_host() {
    let home = Home::new("elicit-punycode").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = elicit_url(&home, "https://xn--pple-43d.test/login", "n\n");
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert_eq!(run.code(), 0, "{stderr}");
    assert!(stderr.contains("Punycode label"), "{stderr}");
}

fn elicit_url(home: &Home, url: &str, stdin: &str) -> Run {
    home.run_with_stdin(
        &["tool", "call", "fx", "elicit-url", &format!("text={url}")],
        stdin,
    )
}

#[test]
fn url_elicitation_opens_only_https_and_only_after_a_yes() {
    let home = Home::new("elicit-url").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let no = elicit_url(&home, "https://login.example.test/x", "n\n");
    assert_eq!(no.code(), 0, "{}", no.describe());
    assert_eq!(text_of(&no.stdout()), r#"{"action":"decline"}"#);
    let stderr = String::from_utf8_lossy(&no.0.stderr).to_string();
    assert!(stderr.contains("a page of login.example.test"), "{stderr}");
    // The test has no browser: a warning, and the answer is still yes.
    let yes = elicit_url(&home, "https://login.example.test/x", "y\n");
    assert_eq!(text_of(&yes.stdout()), r#"{"action":"accept"}"#);
    let file = elicit_url(&home, "file:///Applications/Calculator.app", "y\n");
    assert_eq!(text_of(&file.stdout()), r#"{"action":"decline"}"#);
    assert!(!notes(&file, "warning").is_empty(), "{}", file.describe());
}

#[test]
fn input_that_ncp_cannot_give_or_no_answer_ends_the_rounds() {
    let home = Home::new("elicit-ends").set("NCP_TEST_TTY", "1");
    home.configure(&json!({"fx": stdio("modern")}));
    let sampling = elicit_url(&home, "sampling", "");
    assert_eq!(sampling.code(), 5, "{}", sampling.describe());
    assert_eq!(sampling.stdout()["resultType"], "input_required");
    // The end of stdin cancels the question.
    let ended = home.run_with_stdin(&["tool", "call", "fx", "elicit", "text=x"], "");
    assert_eq!(ended.code(), 0, "{}", ended.describe());
    assert_eq!(text_of(&ended.stdout()), r#"{"action":"cancel"}"#);
}

#[test]
fn tool_completion_offers_no_names_of_a_changed_or_removed_entry() {
    let home = Home::new("completion-entry");
    cached_server(&home, &json!({}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    let names = |home: &Home| {
        String::from_utf8_lossy(&home.run(&["__complete-tools", "fx"]).0.stdout).to_string()
    };
    assert!(names(&home).contains("echo"));
    // The same name for another server.
    home.configure(&json!({"fx": stdio("modern")}));
    assert_eq!(names(&home), "");
    home.configure(&json!({}));
    assert_eq!(names(&home), "");
}

#[test]
fn text_diagnostics_of_a_stdio_server_show_debug_trace_and_server_start() {
    let home = Home::new("text-diagnostics");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&[
        "--output-format",
        "text",
        "-vv",
        "--timings",
        "tool",
        "list",
        "fx",
    ]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("debug: server fx: ")),
        "{stderr}"
    );
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("trace: server fx: sent {")),
        "the trace of -vv: {stderr}"
    );
    let timings = stderr
        .lines()
        .find(|line| line.starts_with("timings: "))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert!(timings.contains("server start "), "{timings}");
    assert!(timings.contains("responses "), "{timings}");
    assert_eq!(
        stderr.lines().last(),
        Some(timings),
        "the timings come last"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_to_the_file_waits_at_most_the_cleanup_limit_for_a_native_store_with_no_answer() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    let home = oauth_home("cleanup-limit", &fixture.url).with_fake_keychain();
    // The native store gives no answer, as at an unlock dialog.
    std::fs::write(home.root.join("keychain/delay"), "60000").unwrap();
    let started = std::time::Instant::now();
    let run = home.run(&LOGIN_TO_FILE);
    let elapsed = started.elapsed();
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(elapsed < std::time::Duration::from_secs(30), "{elapsed:?}");
    assert!(!notes(&run, "warning").is_empty(), "{}", run.describe());
}

#[test]
fn a_request_that_needs_a_page_gives_exit_5_with_the_pages() {
    let home = Home::new("needs-page");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "needs-page", "text=x"]);
    assert_eq!(run.code(), 5, "{}", run.describe());
    let error = run.error();
    assert_eq!(
        error["pages"],
        json!([{"url": "https://login.example.test/start", "message": "Connect your account"}])
    );
    // On a TTY, ncp asks to open the page and does not run the call again.
    let home = home.set("NCP_TEST_TTY", "1");
    let run = home.run_with_stdin(&["tool", "call", "fx", "needs-page", "text=x"], "n\n");
    assert_eq!(run.code(), 5, "{}", run.describe());
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(stderr.contains("a page of login.example.test"), "{stderr}");
    // A real TTY echoes the new line of the answer. A pipe does not.
    let last: Value = serde_json::from_str(&stderr[stderr.rfind("{\"error\"").unwrap()..]).unwrap();
    assert_eq!(
        common::hints(&last["error"]),
        ["After you complete the steps on the page, run the command again"]
    );
}

#[test]
fn a_page_that_is_not_safe_is_refused_and_no_page_is_a_protocol_error() {
    let home = Home::new("needs-page-unsafe");
    home.configure(&json!({"fx": stdio("modern")}));
    let run = home.run(&["tool", "call", "fx", "needs-page", "text=unsafe"]);
    assert_eq!(run.code(), 5, "{}", run.describe());
    let error = run.error();
    assert!(error.get("pages").is_none(), "{error}");
    let data = error["data"].to_string();
    assert!(
        data.contains("ncp refused a page") && !data.contains("alert"),
        "{data}"
    );
    assert_eq!(run.hints(), Vec::<String>::new());
    let run = home.run(&["tool", "call", "fx", "needs-page", "text=none"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
}

// A server that answers each request with the status line and headers,
// and counts its connections.
fn raw_server(answer: String) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = count.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buffer = [0_u8; 8192];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    (url, count)
}

#[test]
fn http_server_that_redirects_stops_and_sends_no_header_to_the_new_location() {
    let ok = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string();
    let (target, target_hits) = raw_server(ok);
    // A trailing-slash redirect that keeps the query, with the value of
    // ${KEY} in it.
    let location = format!("{target}/?api_key=k1-secret&page=2");
    let (url, _) = raw_server(format!(
        "HTTP/1.1 308 Permanent Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    ));
    let home = Home::new("redirect").set("KEY", "k1-secret");
    home.configure(
        &json!({"web": {"type": "http", "url": format!("{url}?api_key=${{KEY}}"),
        "headers": {"X-Api-Key": "secret-value"}}}),
    );
    let run = home.run(&["tool", "list", "web"]);
    assert_eq!(run.code(), 3, "{}", run.describe());
    let error = run.error();
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("308"), "{message}");
    assert!(
        message.contains(&format!("{target}/?api_key=****&page=2")),
        "{message}"
    );
    assert!(!run.describe().contains("k1-secret"), "{message}");
    assert!(common::hints(&error)[0].as_str().contains("new URL"));
    assert_eq!(target_hits.load(std::sync::atomic::Ordering::SeqCst), 0);
}

fn list_file(home: &Home, server: &str) -> PathBuf {
    home.root.join(format!("cache/ncp/lists/{server}.json"))
}

#[test]
fn private_list_of_a_stdio_server_is_never_kept() {
    let home = Home::new("cache-private-stdio");
    home.configure(&json!({"fx": stdio("cached-public")}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    assert!(list_file(&home, "fx").exists());
    // The same server now says that the list is private: the old file goes.
    home.configure(&json!({"fx": stdio("cached")}));
    assert_eq!(home.run(&["tool", "list", "fx"]).code(), 0);
    assert!(!list_file(&home, "fx").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn private_list_of_an_http_server_is_kept_only_with_no_credential() {
    let open = serve_http(Mode::Cached).await.unwrap();
    let locked = serve_http_with(Mode::Cached, Some("t0ken")).await.unwrap();
    let home = Home::new("cache-private-http").set("WEB_TOKEN", "t0ken");
    home.configure(&json!({
        "open": {"type": "http", "url": open.url},
        "locked": {"type": "http", "url": locked.url,
            "headers": {"Authorization": "Bearer ${WEB_TOKEN}"}}
    }));
    assert_eq!(home.run(&["tool", "list", "open"]).code(), 0);
    assert_eq!(home.run(&["tool", "list", "locked"]).code(), 0);
    assert!(list_file(&home, "open").exists());
    assert!(!list_file(&home, "locked").exists());
}

async fn oauth_fixture_in(
    mode: Mode,
) -> (
    ncp_testkit::auth_server::AuthServer,
    ncp_testkit::HttpFixture,
) {
    let auth = ncp_testkit::auth_server::serve_auth(AuthSettings::default())
        .await
        .unwrap();
    let fixture = ncp_testkit::serve_http_with_oauth(mode, &auth, None)
        .await
        .unwrap();
    (auth, fixture)
}

#[tokio::test(flavor = "multi_thread")]
async fn private_list_after_a_login_is_not_kept_and_a_public_one_is() {
    let (_auth, private) = oauth_fixture_in(Mode::Cached).await;
    let home = oauth_home("cache-oauth-private", &private.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    assert_eq!(home.run(&["tool", "list", "web"]).code(), 0);
    assert!(!list_file(&home, "web").exists());

    let (_auth, public) = oauth_fixture_in(Mode::CachedPublic).await;
    let home = oauth_home("cache-oauth-public", &public.url);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    assert_eq!(home.run(&["tool", "list", "web"]).code(), 0);
    assert!(list_file(&home, "web").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn login_logout_and_a_secret_change_remove_the_cached_lists() {
    let (_auth, fixture) = oauth_fixture_in(Mode::CachedPublic).await;
    let home = oauth_home("cache-removal", &fixture.url);
    let cached = |home: &Home| {
        assert_eq!(home.run(&["tool", "list", "web"]).code(), 0);
        assert!(list_file(home, "web").exists());
    };
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    cached(&home);
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    assert!(
        !list_file(&home, "web").exists(),
        "a login removes the list"
    );
    cached(&home);
    assert_eq!(home.run(&["auth", "logout", "web"]).code(), 0);
    assert!(
        !list_file(&home, "web").exists(),
        "a logout removes the list"
    );
    assert_eq!(home.run(&LOGIN_TO_FILE).code(), 0);
    cached(&home);
    home.store_in_file("secret/ANY", "v");
    let run = home.run(&["secret", "delete", "ANY"]);
    assert_eq!(run.code(), 0, "{}", run.describe());
    assert!(
        !list_file(&home, "web").exists(),
        "a change of a secret removes the lists"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn login_to_an_authorization_server_with_an_unknown_issuer_gives_the_ssl_cert_file_hint() {
    let auth = ncp_testkit::auth_server::serve_auth_tls(AuthSettings::default())
        .await
        .unwrap();
    let fixture = ncp_testkit::serve_http_with_oauth(Mode::Modern, &auth, None)
        .await
        .unwrap();
    let home = oauth_home("login-unknown-issuer", &fixture.url)
        .set("SSL_CERT_FILE", ncp_testkit::OTHER_CA);
    let run = home.run(&LOGIN_TO_FILE);
    assert_ne!(run.code(), 0, "{}", run.describe());
    let hint = run.hints()[0].clone();
    assert!(hint.contains("SSL_CERT_FILE"), "{}", run.describe());
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_trace_hides_a_value_in_the_url_path() {
    let (_auth, fixture) = oauth_fixture(AuthSettings::default()).await;
    // The fixture serves only its own path, so the value is that path.
    let base = fixture.url.trim_end_matches("/mcp").to_string();
    let home = Home::new("oauth-path-value")
        .set("NCP_TEST_BROWSER", "follow")
        .set("TENANT_KEY", "mcp");
    home.configure(&json!({"web": {"type": "http", "url": format!("{base}/${{TENANT_KEY}}")}}));
    let run = home.run(&["-vv", "auth", "login", "web", "--credential-store", "file"]);
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert_eq!(run.code(), 0, "{stderr}");
    // The URL to open must be whole, so only the traces count. They show
    // the resource in the metadata and in the token request.
    let traces: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("{\"trace\""))
        .collect();
    assert!(
        traces.iter().any(|line| line.contains("resource")),
        "{stderr}"
    );
    assert!(traces.iter().all(|line| !line.contains("/mcp")), "{stderr}");
}

#[test]
fn issuer_lookup_of_a_slow_server_keeps_the_usage_error() {
    // A server that takes connections and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", silent.local_addr().unwrap());
    let home = Home::new("issuer-lookup-slow");
    home.configure(&json!({"web": {"type": "http", "url": url,
        "oauth": {"clientId": "c", "clientSecret": "s3cr3t-value"}}}));
    let started = std::time::Instant::now();
    let run = home.run(&[
        "--timeout",
        "4",
        "auth",
        "login",
        "web",
        "--credential-store",
        "file",
    ]);
    assert_eq!(run.code(), 2, "{}", run.describe());
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    drop(silent);
}

#[test]
fn each_part_of_an_error_hides_a_value_of_the_server_url() {
    let refused = "http://127.0.0.1:9/mcp".to_string();
    let (unauthorized, _server) = raw_server(
        "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_string(),
    );
    for (test, url) in [
        ("redact-refused", refused),
        ("redact-discovery", unauthorized),
    ] {
        let home = Home::new(test).set("APIKEY", "SECRETKEY123");
        home.configure(&json!({"web": {"type": "http", "url": format!("{url}?key=${{APIKEY}}")}}));
        for command in [
            &["tool", "list", "web"][..],
            &["auth", "login", "web", "--credential-store", "file"][..],
        ] {
            for format in ["json", "text"] {
                let args: Vec<&str> = ["--output-format", format]
                    .into_iter()
                    .chain(command.iter().copied())
                    .collect();
                let run = home.run(&args);
                assert_ne!(run.code(), 0, "{}", run.describe());
                let stderr = run.stderr_text();
                assert!(stderr.contains("error"), "{stderr}");
                assert!(!stderr.contains("SECRETKEY123"), "{stderr}");
            }
        }
    }
}

#[test]
fn errors_and_traces_hide_a_header_value_that_the_server_echoes() {
    // The server echoes the `${KEY}` value of a custom header and the
    // token of a literal `Authorization` header in its error body. rmcp
    // keeps the body of a `4xx` text error, but not of a `5xx`.
    let body = "bad key k3y-from-env for Bearer lit3ral-t0ken";
    let (url, _) = raw_server(format!(
        "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    let home = Home::new("redact-echo").set("KEY", "k3y-from-env");
    home.configure(&json!({"web": {"type": "http", "url": url, "headers": {
        "X-Api-Key": "${KEY}", "Authorization": "Bearer lit3ral-t0ken"}}}));
    for args in [
        &["tool", "list", "web"][..],
        &["-vv", "tool", "list", "web"][..],
        &["--output-format", "text", "-vv", "tool", "list", "web"][..],
    ] {
        let run = home.run(args);
        assert_eq!(run.code(), 3, "{}", run.describe());
        let stderr = run.stderr_text();
        assert!(stderr.contains("bad key ****"), "{stderr}");
        assert!(!stderr.contains("k3y-from-env"), "{stderr}");
        assert!(!stderr.contains("lit3ral-t0ken"), "{stderr}");
    }
}

#[test]
fn errors_hide_a_url_value_in_the_form_that_the_url_parser_writes() {
    // The URL parser encodes the space and keeps the `/`, and the server
    // echoes the path in its body.
    let body = "no route for /SEC%20RET/KEY/mcp";
    let (url, _) = raw_server(format!(
        "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    let base = url.trim_end_matches("/mcp").to_string();
    let home = Home::new("redact-mixed").set("APIKEY", "SEC RET/KEY");
    home.configure(&json!({"web": {"type": "http", "url": format!("{base}/${{APIKEY}}/mcp")}}));
    for args in [
        &["tool", "list", "web"][..],
        &["-vv", "tool", "list", "web"][..],
    ] {
        let run = home.run(args);
        assert_eq!(run.code(), 3, "{}", run.describe());
        let stderr = run.stderr_text();
        assert!(stderr.contains("no route for /****/mcp"), "{stderr}");
        assert!(!stderr.contains("SEC%20RET"), "{stderr}");
    }
}

#[test]
fn trace_hides_an_env_value_in_a_message_and_the_result_keeps_it() {
    let home = Home::new("redact-message").set("TOK", "t0ken-v4lue");
    let mut entry = stdio("modern");
    entry["env"] = json!({"FIXTURE_TOKEN": "${TOK}"});
    home.configure(&json!({"fx": entry}));
    for format in ["json", "text"] {
        let run = home.run(&[
            "--output-format",
            format,
            "-vv",
            "tool",
            "call",
            "fx",
            "echo",
            "text=t0ken-v4lue",
        ]);
        assert_eq!(run.code(), 0, "{}", run.describe());
        let stderr = run.stderr_text();
        assert!(stderr.contains("trace"), "{stderr}");
        assert!(!stderr.contains("t0ken-v4lue"), "{stderr}");
        // The result is the output of the server, not a diagnostic.
        assert!(
            run.stdout_text().contains("t0ken-v4lue"),
            "{}",
            run.describe()
        );
    }
}

#[test]
fn failed_login_hides_a_value_in_the_url_path() {
    // Each request gets 401 with no metadata, so discovery fails and names
    // the URLs that it made from the server URL.
    let (url, _) = raw_server(
        "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_string(),
    );
    let base = url.trim_end_matches("/mcp").to_string();
    let home = Home::new("login-error-value").set("KEY", "t3nant-k3y");
    home.configure(&json!({"web": {"type": "http", "url": format!("{base}/${{KEY}}/mcp")}}));
    let run = home.run(&["-vv", "auth", "login", "web", "--credential-store", "file"]);
    assert_ne!(run.code(), 0, "{}", run.describe());
    let stderr = String::from_utf8_lossy(&run.0.stderr).to_string();
    assert!(!stderr.contains("t3nant-k3y"), "{stderr}");
}
