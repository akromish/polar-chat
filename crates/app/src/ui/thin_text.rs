#[cfg(target_os = "macos")]
pub fn prefer() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSUserDefaults};

    let key = NSString::from_str("AppleFontSmoothing");
    let off = NSNumber::new_i32(0);
    let off: &AnyObject = &off;
    let defaults = NSDictionary::from_slices(&[&*key], &[off]);
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
}

#[cfg(not(target_os = "macos"))]
pub fn prefer() {}
