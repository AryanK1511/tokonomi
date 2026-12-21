use std::process::ExitCode;

fn main() -> ExitCode {
    match tokonomi_cli::cli::run_cli(std::env::args_os()) {
        Ok(output) if output.is_empty() => ExitCode::SUCCESS,
        Ok(output) => {
            if output.ends_with('\n') {
                print!("{output}");
            } else {
                println!("{output}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
