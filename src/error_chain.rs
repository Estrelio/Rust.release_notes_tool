/// The messages of an error's sources, each after `": "`, for a one-line log message.
pub fn describe_causes(error: &dyn std::error::Error) -> String {
    let mut causes = String::new();
    let mut source = error.source();
    while let Some(cause) = source {
        causes.push_str(": ");
        causes.push_str(&cause.to_string());
        source = cause.source();
    }
    causes
}
