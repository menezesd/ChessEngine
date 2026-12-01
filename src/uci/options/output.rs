use std::fmt::{Display, Write};

pub(super) fn write_spin(
    output: &mut String,
    name: &str,
    default: impl Display,
    min: impl Display,
    max: impl Display,
) {
    writeln!(
        output,
        "option name {name} type spin default {default} min {min} max {max}"
    )
    .expect("writing to a String cannot fail");
}

pub(super) fn write_check(output: &mut String, name: &str, default: bool) {
    writeln!(output, "option name {name} type check default {default}")
        .expect("writing to a String cannot fail");
}

pub(super) fn write_string(output: &mut String, name: &str, default: &str) {
    writeln!(output, "option name {name} type string default {default}")
        .expect("writing to a String cannot fail");
}
