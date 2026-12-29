/// Extract the common fixture flag and retain app-specific arguments.
pub fn arguments() -> (bool, Vec<String>) {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let disabled = args.iter().position(|arg| arg == "--no-web-ui");
    if let Some(index) = disabled {
        args.remove(index);
    }
    (disabled.is_some(), args)
}

pub fn enabled(disabled: bool) -> Result<bool, &'static str> {
    if disabled {
        return Ok(false);
    }
    match std::env::var("SOULSTEADS_WEB_UI").as_deref() {
        Ok("true" | "1") | Err(std::env::VarError::NotPresent) => Ok(true),
        Ok("false" | "0") => Ok(false),
        _ => Err("SOULSTEADS_WEB_UI must be true, false, 1, or 0"),
    }
}
