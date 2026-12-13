fn main() {
    let tz = iana_time_zone::get_timezone().unwrap_or_default();
    println!("{} {} {tz}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
}
