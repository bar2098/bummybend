fn main() {
    // OpenH264 is C++ and its runtime is linked in statically (CXXSTDLIB=c++_static in build.sh), so the APK
    // carries no extra library. The static runtime keeps `operator new` and friends in a second archive, which
    // the app library and the self-test tool both need on their link line.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg=-lc++abi");
    }
}
