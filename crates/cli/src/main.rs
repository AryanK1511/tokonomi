use std::process::ExitCode;

fn main() -> ExitCode {
    match tokonomi_cli::cli::run_cli(std::env::args_os()) {
        Ok(output) => {
            print!("{}", formatted(output));
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn formatted(mut output: String) -> String {
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output
}

#[test]
fn empty_output_does_not_append_to_forwarded_json() {
    assert_eq!(formatted(String::new()), "");
    assert_eq!(formatted("ok".into()), "ok\n");
    assert_eq!(formatted("ok\n".into()), "ok\n");
}
