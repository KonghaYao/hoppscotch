use std::{env, fs, path::PathBuf};

fn main() {
    let dir = PathBuf::from("../prisma/migrations");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut migrations = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.join("migration.sql").is_file())
        .collect::<Vec<_>>();
    migrations.sort();
    assert!(!migrations.is_empty());
    let mut code = String::from("&[\n");
    for m in migrations {
        let name = m.file_name().unwrap().to_str().unwrap();
        code.push_str(&format!(
            "({name:?}, include_str!({:?})),\n",
            m.join("migration.sql").canonicalize().unwrap()
        ));
    }
    code.push(']');
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("migrations.rs"),
        code,
    )
    .unwrap();
}
