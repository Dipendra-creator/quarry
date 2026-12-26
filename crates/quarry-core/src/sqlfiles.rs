//! SQL kept in files, such as in a folder that a team shares with git: which
//! ones there are, and writing them without losing someone else's change.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

/// More files than anyone looks through in a list.
pub const MOST: usize = 2000;
const DEPTH: usize = 8;

/// The `.sql` files of a folder and the folders in it, as paths from there.
/// Leaves out hidden folders and those that hold other people's code.
pub fn list(folder: &Path) -> Result<Vec<PathBuf>> {
    std::fs::read_dir(folder).with_context(|| format!("{} cannot be read", folder.display()))?;
    let mut out = vec![];
    let mut left = vec![(PathBuf::new(), 0)];
    while let Some((at, depth)) = left.pop() {
        let Ok(entries) = std::fs::read_dir(folder.join(&at)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // Links are not followed, so none can lead around in a circle.
            let Ok(kind) = e.file_type() else { continue };
            if name.starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                if depth < DEPTH && !matches!(name.as_str(), "node_modules" | "target" | "vendor" | "venv" | "dist") {
                    left.push((at.join(&name), depth + 1));
                }
            } else if Path::new(&name).extension().is_some_and(|x| x.eq_ignore_ascii_case("sql")) {
                out.push(at.join(&name));
            }
        }
    }
    // Files of a folder together, those at the top first.
    out.sort_by_key(|p| (p.parent().map(|d| d.to_string_lossy().to_lowercase()), p.file_name().map(|n| n.to_string_lossy().to_lowercase())));
    out.truncate(MOST);
    Ok(out)
}

/// A file that is open in an editor.
#[derive(Clone, Debug, PartialEq)]
pub struct SqlFile {
    pub path: PathBuf,
    /// What it held when it was last read or written here.
    pub text: String,
    form: Form,
}

/// How the text stands in the file, to write it back the same way.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Form {
    /// Its lines end as on Windows.
    crlf: bool,
    bom: bool,
    /// Not UTF-8, such as what SQL Server Management Studio may save.
    other: bool,
}

const BOM: &str = "\u{feff}";

fn read(path: &Path) -> Result<(String, Form)> {
    let bytes = std::fs::read(path)?;
    let text = crate::newtable::decode(&bytes);
    let form = Form { crlf: text.contains("\r\n"), bom: bytes.starts_with(BOM.as_bytes()), other: std::str::from_utf8(&bytes).is_err() || bytes.contains(&0) };
    let text = text.trim_start_matches(BOM);
    Ok((if form.crlf { text.replace("\r\n", "\n") } else { text.to_string() }, form))
}

impl SqlFile {
    pub fn open(path: &Path) -> Result<Self> {
        let (text, form) = read(path).with_context(|| format!("{} cannot be read", path.display()))?;
        Ok(Self { path: path.to_path_buf(), text, form })
    }

    /// A file to be written for the first time.
    pub fn new(path: &Path) -> Self {
        Self { path: path.to_path_buf(), text: String::new(), form: Form::default() }
    }

    /// For text whose file may have been changed by others since: saving it
    /// asks first unless the file holds the same.
    pub fn unsure(mut self) -> Self {
        self.text = "\0".into();
        self
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The file as it is now, when another program has changed it since.
    pub fn changed(&self) -> Option<Self> {
        let now = Self::open(&self.path).ok()?;
        (now.text != self.text).then_some(now)
    }

    pub fn save(&mut self, text: &str) -> Result<()> {
        if self.form.other {
            bail!("{} is not kept as UTF-8, and saving would change how other programs read it. Use \"Save as .sql file...\" to make a copy.", self.name());
        }
        let mut out = if self.form.crlf { text.replace('\n', "\r\n") } else { text.to_string() };
        if self.form.bom {
            out.insert_str(0, BOM);
        }
        std::fs::write(&self.path, out).with_context(|| format!("{} cannot be written", self.path.display()))?;
        self.text = text.to_string();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_writes() {
        let dir = std::env::temp_dir().join(format!("quarry-sqlfiles-{}", uuid::Uuid::new_v4()));
        for (name, text) in [("b.sql", "select 1"), ("A.SQL", "x"), ("notes.txt", "x"), ("reports/sales.sql", "select 2;\r\nselect 3;"), (".git/x.sql", "x"), ("node_modules/p/x.sql", "x")] {
            let p = dir.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let found: Vec<String> = list(&dir).unwrap().iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(found, ["A.SQL", "b.sql", "reports/sales.sql"]);
        assert!(list(&dir.join("gone")).is_err());

        let mut f = SqlFile::open(&dir.join("reports/sales.sql")).unwrap();
        assert_eq!((f.text.as_str(), f.name().as_str(), f.changed()), ("select 2;\nselect 3;", "sales.sql", None));
        f.save("select 4;\nselect 5;").unwrap();
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), "select 4;\r\nselect 5;", "its line ends stay");
        std::fs::write(&f.path, "from elsewhere").unwrap();
        assert_eq!(f.changed().unwrap().text, "from elsewhere");
        // The mark at the start stays, and what is not UTF-8 is left alone.
        std::fs::write(&f.path, "\u{feff}select 1").unwrap();
        let mut f = SqlFile::open(&f.path).unwrap();
        f.save("select 2").unwrap();
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), "\u{feff}select 2");
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("select 1".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(&f.path, &wide).unwrap();
        let mut f = SqlFile::open(&f.path).unwrap();
        assert_eq!(f.text, "select 1");
        assert!(f.save("select 2").is_err());
        assert_eq!(std::fs::read(&f.path).unwrap(), wide);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
