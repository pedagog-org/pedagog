//! `cargo xtask kind-restore-check`: a backup and its restore on kind, end to
//! end. Course A and its object are backed up; then course B and its object
//! arrive and A's object is deleted; the restore brings A and its object back,
//! drops B, keeps B's object (newer than the backup), and a logged-in session
//! still works. Then: newer objects deleted (and kept by the backup taken
//! before that restore), a check while serving, and retention; and jobs is
//! refused a Job holding the backups' keys. Run by the nightly e2e workflow
//! after `cargo xtask e2e`.

use std::io::Write;
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use pedagog_e2e::{Forward, Persona, Result, kubectl, ok, sql};

use crate::backup::{self, Kind, NAMESPACE, Newer, Restore, What};
use crate::{build_hammer, shown};

const EMAIL: &str = "restore-check@kind.local";
const HELPER: &str = "restore-check-garage";
const RCLONE: &str = "docker.io/rclone/rclone:1.76.1@sha256:62dae32d3bf7a5d665b6bdb184ae8a154f94a4ef3481de0172d9f25768166134";

pub(crate) fn run() -> Result<()> {
    let context = backup::kind();
    if !backup::installed(context) {
        return Err("kind has no backups: run kind-deploy first".into());
    }
    jobs_is_refused_the_keys()?;
    build_hammer()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (a, b) = (format!("restore-a-{stamp}"), format!("restore-b-{stamp}"));
    let replaced_before = replaced()?;
    let garage = Garage::start()?;
    let persona = Persona::new("restore-check", EMAIL);
    shown(&mut kubectl(&[
        "-n",
        "pedagog-system",
        "exec",
        "deploy/pedagog-api",
        "--",
        "/usr/local/bin/pedagog-api",
        "add-admin",
        EMAIL,
    ]))?;
    {
        let _forwards = Forward::api_and_mail()?;
        persona.login()?;
    }

    course(&a)?;
    garage.put(&object(&a), "a")?;
    let name = backup::backup(context, Kind::Manual)?;
    course(&b)?;
    garage.put(&object(&b), "b")?;
    garage.delete(&object(&a))?;

    let all = |newer| Restore {
        backup: name.clone(),
        what: What::all(),
        check: false,
        newer: Some(newer),
    };
    let newer = backup::restore(context, &all(Newer::Keep))?;
    expect(has_course(&a)?, "course A is back")?;
    expect(!has_course(&b)?, "course B, made after the backup, is gone")?;
    expect(garage.has(&object(&a))?, "A's deleted object is back")?;
    expect(
        garage.has(&object(&b))?,
        "B's object, newer than the backup, is kept",
    )?;
    expect(newer >= 1, "the check counted B's object as newer")?;
    {
        let _forwards = Forward::api_and_mail()?;
        let (signed_in, said) = persona.says(&["whoami"])?;
        expect(
            signed_in,
            &format!("the session survives the restore: {said}"),
        )?;
    }

    backup::restore(context, &all(Newer::Delete))?;
    expect(
        !garage.has(&object(&b))?,
        "B's object is deleted when asked",
    )?;
    let before = garage.latest("manual")?;
    expect(
        garage
            .index(&format!("manual/{before}"))?
            .contains(&format!("pedagog/{}", object(&b))),
        "the backup taken before that restore still has B's object",
    )?;

    backup::restore(
        context,
        &Restore {
            backup: name,
            what: What::all(),
            check: true,
            newer: None,
        },
    )?;

    retention(context, &garage)?;

    sql(&format!(
        "DELETE FROM assignment_uploads WHERE assignment_id IN (SELECT id FROM assignments WHERE course_id = '{a}'); \
         DELETE FROM assignments WHERE course_id = '{a}'; DELETE FROM courses WHERE id = '{a}'"
    ))?;
    garage.delete(&object(&a))?;
    for db in replaced()? {
        if !replaced_before.contains(&db) {
            sql_on("postgres", &format!("DROP DATABASE {db}"))?;
        }
    }
    println!("restore check: all passed");
    Ok(())
}

/// The Job [`create_as_jobs`] sends.
fn job_json(name: &str, extra: &str) -> String {
    format!(
        r#"{{"apiVersion":"batch/v1","kind":"Job","metadata":{{"name":"{name}","namespace":"{NAMESPACE}"}},
"spec":{{"template":{{"spec":{{"restartPolicy":"Never","containers":[{{"name":"c","image":"{RCLONE}"}}]{extra}}}}}}}}}"#
    )
}

/// A Job in pedagog-data as jobs would create it (server-side dry run), with
/// `extra` added to its pod spec: whether it was allowed, and what was said.
fn create_as_jobs(name: &str, extra: &str) -> Result<(bool, String)> {
    let job = job_json(name, extra);
    let mut child = kubectl(&[
        "create",
        "--dry-run=server",
        "--as=system:serviceaccount:pedagog-builds:pedagog-jobs",
        "-f",
        "-",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(job.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), said.trim().to_owned()))
}

/// The admission policy: jobs may still create a Job in pedagog-data (the
/// registry's GC), but not one that mounts or reads the backups' keys.
fn jobs_is_refused_the_keys() -> Result<()> {
    let (allowed, said) = create_as_jobs("keys-check-plain", "")?;
    expect(
        allowed,
        &format!("jobs may create a plain Job in {NAMESPACE}: {said}"),
    )?;
    for (name, extra) in [
        (
            "keys-check-volume",
            r#","volumes":[{"name":"k","secret":{"secretName":"garage-backups-key"}}]"#,
        ),
        (
            "keys-check-env",
            r#","initContainers":[{"name":"i","image":"x","envFrom":[{"secretRef":{"name":"garage-restore-key"}}]}]"#,
        ),
    ] {
        let (allowed, said) = create_as_jobs(name, extra)?;
        expect(
            !allowed && said.contains("pedagog-jobs may not"),
            &format!("jobs is refused a Job holding a backups key ({name}): {said}"),
        )?;
    }
    Ok(())
}

fn expect(ok: bool, what: &str) -> Result<()> {
    if ok {
        println!("ok: {what}");
        Ok(())
    } else {
        Err(format!("restore check failed: {what}"))
    }
}

/// The object key of course `c`'s one upload.
fn object(c: &str) -> String {
    format!("assignments/{c}/x/t.tgz")
}

/// A course with one assignment whose upload names [`object`].
fn course(c: &str) -> Result<()> {
    sql(&format!(
        "INSERT INTO courses (id, name) VALUES ('{c}', '{c}'); \
         INSERT INTO assignments (course_id, slug, name) VALUES ('{c}', 'x', 'X'); \
         INSERT INTO assignment_uploads (assignment_id, tree_hash, object_key, size_bytes) \
           SELECT id, 't', '{}', 1 FROM assignments WHERE course_id = '{c}'",
        object(c)
    ))
    .map(drop)
}

fn has_course(c: &str) -> Result<bool> {
    Ok(sql(&format!("SELECT count(*) FROM courses WHERE id = '{c}'"))? == "1")
}

/// Databases a restore set aside.
fn replaced() -> Result<Vec<String>> {
    Ok(sql_on(
        "postgres",
        "SELECT datname FROM pg_database WHERE datname LIKE 'pedagog_replaced_%'",
    )?
    .lines()
    .map(str::to_owned)
    .collect())
}

fn sql_on(db: &str, query: &str) -> Result<String> {
    ok(&mut kubectl(&[
        "-n",
        NAMESPACE,
        "exec",
        "deploy/postgres",
        "--",
        "psql",
        "-U",
        "pedagog",
        "-d",
        db,
        "-tAc",
        query,
    ]))
    .map(|s| s.trim().to_owned())
}

/// Keeping two manual backups for a moment: one more leaves two, and every
/// folder of removed objects is no older than the oldest backup kept.
fn retention(context: &str, garage: &Garage) -> Result<()> {
    let settings = ok(&mut kubectl(&[
        "-n",
        NAMESPACE,
        "get",
        "configmap",
        "-l",
        "app.kubernetes.io/part-of=pedagog-backup",
        "-o",
        "name",
    ]))?
    .lines()
    .rfind(|n| n.contains("postgres-backup-settings"))
    .map(str::to_owned)
    .ok_or("no postgres-backup-settings ConfigMap")?;
    let keep = |n: &str| {
        ok(&mut kubectl(&[
            "-n",
            NAMESPACE,
            "patch",
            &settings,
            "-p",
            &format!(r#"{{"data":{{"keep-manual":"{n}"}}}}"#),
        ]))
    };
    keep("2")?;
    let made = backup::backup(context, Kind::Manual);
    keep("5")?;
    made?;
    let manual = garage.list("pedagog-backups/manual/")?;
    let dumps = manual.iter().filter(|f| f.ends_with(".dump")).count();
    expect(
        dumps == 2,
        &format!("two manual backups are kept, not {dumps}"),
    )?;
    let mut kept: Vec<String> = Vec::new();
    for r in ["nightly", "upgrade", "manual"] {
        kept.extend(
            garage
                .list(&format!("pedagog-backups/{r}/"))?
                .iter()
                .filter_map(|f| f.strip_suffix(".dump").map(str::to_owned)),
        );
    }
    let oldest = kept.iter().min().cloned().unwrap_or_default();
    let gone = garage.list("pedagog-backups/objects/gone/")?;
    expect(
        gone.iter()
            .all(|g| g.trim_end_matches('/') >= oldest.as_str()),
        "removed objects older than every kept backup are pruned",
    )
}

/// A pod with rclone and the restore key (it reads backups and writes the
/// app buckets), for putting objects in place and looking at them.
struct Garage;

impl Garage {
    fn start() -> Result<Self> {
        let _ = ok(&mut kubectl(&[
            "-n",
            NAMESPACE,
            "delete",
            "pod",
            HELPER,
            "--ignore-not-found",
            "--wait",
        ]));
        let pod = format!(
            r#"{{"apiVersion":"v1","kind":"Pod","metadata":{{"name":"{HELPER}","namespace":"{NAMESPACE}","labels":{{"app":"postgres-backup"}}}},
"spec":{{"restartPolicy":"Never","securityContext":{{"runAsNonRoot":true,"runAsUser":70}},
"containers":[{{"name":"rclone","image":"{RCLONE}","command":["sleep","3600"],"env":[
{{"name":"HOME","value":"/tmp"}},
{{"name":"RCLONE_CONFIG_GARAGE_TYPE","value":"s3"}},{{"name":"RCLONE_CONFIG_GARAGE_PROVIDER","value":"Other"}},
{{"name":"RCLONE_CONFIG_GARAGE_ENDPOINT","value":"http://garage-service.pedagog-data.svc:3900"}},
{{"name":"RCLONE_CONFIG_GARAGE_REGION","value":"garage"}},{{"name":"RCLONE_CONFIG_GARAGE_FORCE_PATH_STYLE","value":"true"}},
{{"name":"RCLONE_S3_NO_CHECK_BUCKET","value":"true"}},
{{"name":"RCLONE_CONFIG_GARAGE_ACCESS_KEY_ID","valueFrom":{{"secretKeyRef":{{"name":"garage-restore-key","key":"access-key-id"}}}}}},
{{"name":"RCLONE_CONFIG_GARAGE_SECRET_ACCESS_KEY","valueFrom":{{"secretKeyRef":{{"name":"garage-restore-key","key":"secret-access-key"}}}}}}]}}]}}}}"#
        );
        let mut child = kubectl(&["apply", "-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        child
            .stdin
            .take()
            .ok_or("no stdin")?
            .write_all(pod.as_bytes())
            .map_err(|e| e.to_string())?;
        if !child.wait().map_err(|e| e.to_string())?.success() {
            return Err("couldn't start the Garage helper pod".into());
        }
        shown(&mut kubectl(&[
            "-n",
            NAMESPACE,
            "wait",
            "--for=condition=Ready",
            &format!("pod/{HELPER}"),
            "--timeout=120s",
        ]))?;
        Ok(Self)
    }

    fn rclone(&self, args: &[&str]) -> std::process::Command {
        let mut all = vec!["-n", NAMESPACE, "exec", "-i", HELPER, "--", "rclone"];
        all.extend_from_slice(args);
        kubectl(&all)
    }

    /// Put `text` at `key` in the `pedagog` bucket.
    fn put(&self, key: &str, text: &str) -> Result<()> {
        let target = format!("garage:pedagog/{key}");
        let mut child = self
            .rclone(&["rcat", &target])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        child
            .stdin
            .take()
            .ok_or("no stdin")?
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
        if child.wait().map_err(|e| e.to_string())?.success() {
            Ok(())
        } else {
            Err(format!("couldn't put {key}"))
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        ok(&mut self.rclone(&["deletefile", &format!("garage:pedagog/{key}")])).map(drop)
    }

    fn has(&self, key: &str) -> Result<bool> {
        Ok(
            !ok(&mut self.rclone(&["lsf", &format!("garage:pedagog/{key}")]))?
                .trim()
                .is_empty(),
        )
    }

    /// The names under `path` (`<bucket>/<folder>/`), files and folders.
    fn list(&self, path: &str) -> Result<Vec<String>> {
        Ok(ok(&mut self.rclone(&["lsf", &format!("garage:{path}")]))?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// The newest backup of kind `reason`, by its time.
    fn latest(&self, reason: &str) -> Result<String> {
        self.list(&format!("pedagog-backups/{reason}/"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".dump"))
            .max()
            .map(str::to_owned)
            .ok_or_else(|| format!("no {reason} backups"))
    }

    /// A backup's object index, unzipped.
    fn index(&self, name: &str) -> Result<String> {
        let gz = self
            .rclone(&[
                "cat",
                &format!("garage:pedagog-backups/objects/index/{name}.txt.gz"),
            ])
            .output()
            .map_err(|e| e.to_string())?;
        let mut gunzip = std::process::Command::new("gzip")
            .args(["-dc"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        gunzip
            .stdin
            .take()
            .ok_or("no stdin")?
            .write_all(&gz.stdout)
            .map_err(|e| e.to_string())?;
        let out = gunzip.wait_with_output().map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

impl Drop for Garage {
    fn drop(&mut self) {
        let _ = kubectl(&["-n", NAMESPACE, "delete", "pod", HELPER, "--wait=false"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_jobs_sent_as_pedagog_jobs_are_json() {
        for extra in [
            "",
            r#","volumes":[{"name":"k","secret":{"secretName":"garage-backups-key"}}]"#,
        ] {
            let job: serde_json::Value = serde_json::from_str(&job_json("x", extra)).unwrap();
            assert_eq!(job["spec"]["template"]["spec"]["restartPolicy"], "Never");
        }
    }
}
