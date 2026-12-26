fn main() {
    let mut raw = std::env::args_os();
    let argv0 = raw
        .next()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rsh".to_string());
    let args: Vec<String> = raw.map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(rsh::cli::run_with_argv0(&argv0, &args));
}
