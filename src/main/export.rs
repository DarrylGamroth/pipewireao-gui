//! Native destination selection and atomic saves for workstation exports.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};

fn save_file(path: &Path, encode: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    // Follow an existing symbolic link, as a direct write would.
    let target = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_symlink() => Some(fs::canonicalize(path)?),
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let path = target.as_deref().unwrap_or(path);
    let permissions = match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            // Check write access without truncating the existing file.
            Some(
                OpenOptions::new()
                    .write(true)
                    .open(path)?
                    .metadata()?
                    .permissions(),
            )
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Destination is not a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    if permissions.is_none() {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut staged = builder.tempfile_in(directory)?;
    encode(staged.as_file_mut())?;
    let replace = permissions.is_some();
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions)?;
    }
    staged.as_file().sync_all()?;
    if replace {
        staged.persist(path)?;
    } else {
        staged.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) struct ExportJob(Receiver<Result<Option<String>, String>>);

impl ExportJob {
    fn start(
        filename: String,
        filter: (&'static str, &'static [&'static str]),
        write: impl FnOnce(&mut fs::File) -> io::Result<()> + Send + 'static,
        context: egui::Context,
    ) -> Self {
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let result = (|| {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter(filter.0, filter.1)
                    .set_file_name(filename)
                    .save_file()
                else {
                    return Ok(None);
                };
                save_file(&path, write).map_err(|error| error.to_string())?;
                Ok(Some(path.display().to_string()))
            })();
            let _ = send.send(result);
            context.request_repaint();
        });
        Self(receive)
    }
}

impl super::PipeWireAoApp {
    pub(super) fn process_exports(&mut self, context: &egui::Context) {
        use pipewireao_gui::export;
        if let Some(result) = self
            .export_job
            .as_ref()
            .and_then(|job| match job.0.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Export worker stopped".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            })
        {
            self.export_job = None;
            let status = match result {
                Ok(Some(path)) => format!("Saved {path}"),
                Ok(None) => "Export cancelled".into(),
                Err(error) => format!("Export failed: {error}"),
            };
            export::finish(context, status);
        }
        if self.export_job.is_some() {
            return;
        }
        if let Some((filename, text)) = export::take_text(context) {
            self.export_job = Some(ExportJob::start(
                filename.into(),
                match filename.rsplit_once('.').map(|(_, suffix)| suffix) {
                    Some("csv") => ("CSV", &["csv"]),
                    Some("json") => ("Chrome trace", &["json"]),
                    Some("hlog") => ("HdrHistogram interval log", &["hlog"]),
                    _ => ("Text", &["txt"]),
                },
                move |file| file.write_all(text.as_bytes()),
                context.clone(),
            ));
        } else if let Some(mut export) = export::take(context) {
            export.attach_source_info(self.client_model.snapshot());
            self.export_job = Some(ExportJob::start(
                export.filename,
                ("FITS", &["fits", "fit", "fts"]),
                move |file| {
                    pipewireao_gui::fits_export::write_fits(&export.request, file)
                        .map_err(io::Error::other)
                },
                context.clone(),
            ));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;

    #[test]
    fn export_creates_and_replaces_a_regular_file_through_a_symlink() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.fits");
        let link = directory.path().join("link.fits");
        save_file(&target, |file| file.write_all(b"old FITS")).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&target, &link).unwrap();

        save_file(&link, |file| file.write_all(b"new FITS")).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new FITS");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
    }

    #[test]
    fn failed_export_preserves_the_previous_file() {
        const CHILD: &str = "PIPEWIREAO_GUI_TEST_FITS_FILE_SIZE_LIMIT";
        if let Some(path) = std::env::var_os(CHILD) {
            let mut original_limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: this process only runs this test. Ignore SIGXFSZ so the
            // kernel reports the oversized write through the normal I/O path.
            unsafe {
                assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
                assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut original_limit), 0);
                let limit = libc::rlimit {
                    rlim_cur: 4096,
                    rlim_max: original_limit.rlim_max,
                };
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let result = save_file(Path::new(&path), |file| file.write_all(&[0; 8192]));
            // SAFETY: restore the soft limit before the coverage runtime
            // writes its profile on process exit.
            unsafe {
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &original_limit), 0);
            }
            let error = result.unwrap_err();
            assert_eq!(error.raw_os_error(), Some(libc::EFBIG));
            return;
        }

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("existing.fits");
        let original = b"existing FITS";
        fs::write(&path, original).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!(
                    "{}::failed_export_preserves_the_previous_file",
                    module_path!().split_once("::").unwrap().1
                ),
            ])
            .env(CHILD, &path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
