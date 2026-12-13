//! Submissions as `.zip` downloads: a stored `.tgz` repacked under a folder,
//! with `.pedagog/results.yaml` beside it for staff when the run was graded.
//! Written to any `Write` (no seeking), so a whole class can stream.

use std::io::{Read, Write};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, DateTime, ZipWriter};

/// Where the results file goes inside a submission's folder.
pub const RESULTS_FILE: &str = ".pedagog/results.yaml";

/// One submission's files and what goes beside them.
pub struct Folder {
    /// `""` for a single download, `"<email>/"` in a class's zip.
    pub prefix: String,
    /// The stored `.tgz`.
    pub tgz: Vec<u8>,
    /// When it arrived, as Unix seconds (stored archives carry no times).
    pub arrived: i64,
    /// The graded run's results, as YAML (staff downloads only).
    pub results_yaml: Option<String>,
}

fn stamp(unix: i64) -> DateTime {
    let t =
        time::OffsetDateTime::from_unix_timestamp(unix).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    DateTime::from_date_and_time(
        u16::try_from(t.year()).unwrap_or(1980).max(1980),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
    )
    .unwrap_or_default()
}

/// Add `folder`'s files (and its results file) to `zip`.
pub fn add<W: Write>(zip: &mut ZipWriter<StreamWriter<W>>, folder: &Folder) -> std::io::Result<()> {
    let when = stamp(folder.arrived);
    let options = |executable: bool| {
        SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(when)
            .unix_permissions(if executable { 0o755 } else { 0o644 })
    };
    let mut archive = Archive::new(GzDecoder::new(folder.tgz.as_slice()));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.header().entry_type() != EntryType::Regular {
            continue;
        }
        let path = entry
            .path()?
            .to_string_lossy()
            .trim_start_matches("./")
            .to_owned();
        let executable = entry.header().mode().is_ok_and(|m| m & 0o111 != 0);
        let mut content = Vec::new();
        entry.read_to_end(&mut content)?;
        zip.start_file(format!("{}{path}", folder.prefix), options(executable))
            .map_err(std::io::Error::other)?;
        zip.write_all(&content)?;
    }
    if let Some(yaml) = &folder.results_yaml {
        zip.start_file(format!("{}{RESULTS_FILE}", folder.prefix), options(false))
            .map_err(std::io::Error::other)?;
        zip.write_all(yaml.as_bytes())?;
    }
    Ok(())
}

/// One submission as a whole `.zip`.
pub fn single(folder: &Folder) -> std::io::Result<Vec<u8>> {
    let mut zip = ZipWriter::new_stream(Vec::new());
    add(&mut zip, folder)?;
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tgz(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        ));
        for (path, content, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(*mode);
            header.set_cksum();
            builder.append_data(&mut header, path, *content).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn names(zip: &[u8]) -> Vec<(String, Option<u32>)> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        (0..archive.len())
            .map(|i| {
                let f = archive.by_index(i).unwrap();
                (
                    f.name().unwrap().to_string(),
                    f.unix_mode().map(|m| m & 0o777),
                )
            })
            .collect()
    }

    #[test]
    fn a_submission_zips_with_its_results_for_staff() {
        let files = tgz(&[
            ("linked_list.py", b"x = 1\n", 0o644),
            ("run.sh", b"echo\n", 0o755),
        ]);
        let zipped = single(&Folder {
            prefix: String::new(),
            tgz: files.clone(),
            arrived: 1_792_000_000,
            results_yaml: Some("tests: []\n".into()),
        })
        .unwrap();
        assert_eq!(
            names(&zipped),
            [
                ("linked_list.py".into(), Some(0o644)),
                ("run.sh".into(), Some(0o755)),
                (".pedagog/results.yaml".into(), Some(0o644)),
            ]
        );
        let mut zip = ZipWriter::new_stream(Vec::new());
        add(
            &mut zip,
            &Folder {
                prefix: "linh@ufl.edu/".into(),
                tgz: files,
                arrived: 0,
                results_yaml: None,
            },
        )
        .unwrap();
        let class = zip.finish().unwrap().into_inner();
        assert_eq!(names(&class)[0].0, "linh@ufl.edu/linked_list.py");
        assert_eq!(names(&class).len(), 2, "no results file without one");
    }
}
