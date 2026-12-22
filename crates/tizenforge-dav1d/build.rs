use std::env;
use std::path::PathBuf;

// The file lists of src/meson.build of dav1d 1.5.4.
const COMMON: &[&str] = &[
    "cdf",
    "cpu",
    "ctx",
    "data",
    "decode",
    "dequant_tables",
    "getbits",
    "intra_edge",
    "itx_1d",
    "lf_mask",
    "lib",
    "log",
    "mem",
    "msac",
    "obu",
    "pal",
    "picture",
    "qm",
    "ref",
    "refmvs",
    "scan",
    "tables",
    "thread_task",
    "warpmv",
    "wedge",
];
const PER_BIT_DEPTH: &[&str] = &[
    "cdef_apply",
    "cdef",
    "fg_apply",
    "filmgrain",
    "ipred_prepare",
    "ipred",
    "itx",
    "lf_apply",
    "loopfilter",
    "looprestoration",
    "lr_apply",
    "mc",
    "recon",
];
const ARM32: &[&str] = &[
    "itx",
    "looprestoration_common",
    "msac",
    "refmvs",
    "cdef",
    "filmgrain",
    "ipred",
    "loopfilter",
    "looprestoration",
    "mc",
    "cdef16",
    "filmgrain16",
    "ipred16",
    "itx16",
    "loopfilter16",
    "looprestoration16",
    "mc16",
];

fn config(arm: bool) -> String {
    let arm = u8::from(arm);
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let (x86_64, x86_32) = (u8::from(arch == "x86_64"), u8::from(arch == "x86"));
    let mut text = String::new();
    for (name, value) in [
        ("ARCH_AARCH64", u8::from(arch == "aarch64")),
        ("ARCH_ARM", u8::from(arch == "arm")),
        ("ARCH_X86", x86_64 | x86_32),
        ("ARCH_X86_64", x86_64),
        ("ARCH_X86_32", x86_32),
        ("ARCH_PPC64LE", 0),
        ("ARCH_RISCV", 0),
        ("ARCH_RV32", 0),
        ("ARCH_RV64", 0),
        ("ARCH_LOONGARCH", 0),
        ("ARCH_LOONGARCH32", 0),
        ("ARCH_LOONGARCH64", 0),
        ("CONFIG_8BPC", 1),
        ("CONFIG_16BPC", 1),
        ("CONFIG_LOG", 0),
        ("ENDIANNESS_BIG", 0),
        ("HAVE_ASM", arm),
        // Leaves out the C versions of the functions that have NEON code.
        ("TRIM_DSP_FUNCTIONS", 1),
        ("HAVE_AS_FUNC", 0),
        ("HAVE_AS_ARCH_DIRECTIVE", 0),
        ("HAVE_AS_ARCHEXT_DOTPROD_DIRECTIVE", 0),
        ("HAVE_AS_ARCHEXT_I8MM_DIRECTIVE", 0),
        ("HAVE_AS_ARCHEXT_SVE_DIRECTIVE", 0),
        ("HAVE_AS_ARCHEXT_SVE2_DIRECTIVE", 0),
        ("HAVE_DOTPROD", 0),
        ("HAVE_I8MM", 0),
        ("HAVE_SVE", 0),
        ("HAVE_SVE2", 0),
        ("HAVE_C11_GENERIC", 1),
        ("HAVE_CLOCK_GETTIME", 1),
        ("HAVE_SIGACTION", 1),
        ("HAVE_POSIX_MEMALIGN", 1),
        ("HAVE_MEMALIGN", 0),
        ("HAVE_ALIGNED_ALLOC", 0),
        ("HAVE_DLSYM", 0),
        ("HAVE_SYS_TYPES_H", 1),
        ("HAVE_UNISTD_H", 1),
        ("HAVE_IO_H", 0),
        ("HAVE_PTHREAD_NP_H", 0),
        ("HAVE_GETAUXVAL", 1),
        ("HAVE_ELF_AUX_INFO", 0),
        ("HAVE_PTHREAD_GETAFFINITY_NP", 1),
        ("HAVE_PTHREAD_SETAFFINITY_NP", 1),
        ("HAVE_PTHREAD_SETNAME_NP", 1),
        ("HAVE_PTHREAD_SET_NAME_NP", 0),
    ] {
        text += &format!("#define {name} {value}\n");
    }
    text
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/shim.c");
    // docs.rs has no C compiler for the TV, and the documentation needs no library.
    if env::var_os("DOCS_RS").is_some() {
        return;
    }
    let source = hwcodec_dav1d_src::source_dir();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // The TV target is armv5te with NEON switched on through the target CPU.
    let features = env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    let neon = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm") && features.split(',').any(|f| f == "neon");
    std::fs::write(out.join("config.h"), config(neon)).unwrap();
    std::fs::write(out.join("vcs_version.h"), format!("#define DAV1D_VERSION \"{}\"\n", hwcodec_dav1d_src::VERSION)).unwrap();

    let src = source.join("src");
    let build = |library: &str, bit_depth: Option<&str>, files: Vec<PathBuf>| {
        let mut build = cc::Build::new();
        build
            .std("c11")
            // An unoptimized decoder is too slow for a debug build of an app.
            .opt_level(3)
            .debug(false)
            .warnings(false)
            .flag("-fvisibility=hidden")
            .flag("-fomit-frame-pointer")
            .flag("-ffast-math")
            .define("_GNU_SOURCE", None)
            .define("NDEBUG", None)
            .include(&out)
            .include(&source)
            .include(source.join("include"))
            .include(source.join("include/dav1d"))
            .files(files);
        if let Some(bit_depth) = bit_depth {
            build.define("BITDEPTH", bit_depth);
        }
        build.compile(library);
    };
    // The linker reads the archives in this order, and the shim needs all the others.
    let mut common: Vec<PathBuf> = COMMON.iter().map(|name| src.join(format!("{name}.c"))).collect();
    common.push("src/shim.c".into());
    if neon {
        common.push(src.join("arm/cpu.c"));
        common.extend(ARM32.iter().map(|name| src.join(format!("arm/32/{name}.S"))));
    }
    build("tizenforge_dav1d", None, common);
    let per_bit_depth = || PER_BIT_DEPTH.iter().map(|name| src.join(format!("{name}_tmpl.c"))).collect();
    build("tizenforge_dav1d_8", Some("8"), per_bit_depth());
    build("tizenforge_dav1d_16", Some("16"), per_bit_depth());
}
