//! Builds the interface to the libraries of FFmpeg.

fn main() {
    println!("cargo::rerun-if-changed=src/ffmpeg.c");
    #[cfg(feature = "ffmpeg")]
    {
        let mut build = cc::Build::new();
        build.file("src/ffmpeg.c").warnings(true);
        for name in ["libavformat", "libavcodec", "libavutil"] {
            let library = pkg_config::Config::new()
                .cargo_metadata(false)
                .probe(name)
                .expect("the development files of FFmpeg are installed");
            build.includes(library.include_paths);
        }
        build.compile("reference");
        // After the object files that use them.
        for name in ["libavformat", "libavcodec", "libavutil"] {
            pkg_config::probe_library(name).expect("the library was found before");
        }
    }
}
