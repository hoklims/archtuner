#![forbid(unsafe_code)]
use std::{
    env, fs,
    io::{self, Read},
    process::ExitCode,
};

fn run() -> Result<String, String> {
    let mut args = env::args_os().skip(1);
    let path = args.next();
    if args.next().is_some() {
        return Err("usage: arch-assign [input.json]".into());
    }
    let input = if let Some(path) = path {
        fs::read_to_string(path).map_err(|e| e.to_string())?
    } else {
        let mut input = String::new();
        io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        input
    };
    arch_search::assign_json(&input)
}

fn main() -> ExitCode {
    match run() {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
