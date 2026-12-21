use super::*;
use std::process::Command;

pub(super) const INVALID: &str = "compose_ownership_invalid";
const PROJECT: &str = "com.docker.compose.project";
const OWNER: &str = "org.canary.benchmark.owner";
const RECEIPT: &str = "compose-ownership.json";

pub(super) trait Executor {
    fn command(&self, program: &str, args: &[&str], timeout: u32)
    -> Result<(bool, String, String)>;
}
pub(super) struct Host;
impl Executor for Host {
    fn command(
        &self,
        program: &str,
        args: &[&str],
        timeout: u32,
    ) -> Result<(bool, String, String)> {
        // GNU timeout bounds the client and its children. Never expose inherited
        // Compose overrides or substitute host database credentials into the project.
        let mut cmd = Command::new("/usr/bin/timeout");
        for (k, _) in std::env::vars_os() {
            if k.as_encoded_bytes().starts_with(b"COMPOSE_")
                || k.as_encoded_bytes().starts_with(b"MARIADB_")
            {
                cmd.env_remove(k);
            }
        }
        let out = cmd
            .current_dir("/")
            .args(["--kill-after=5", &timeout.to_string(), program])
            .args(args)
            .output()?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}
pub(super) struct Fixture<'a> {
    e: &'a Experiment,
    p: &'a Participant,
    executor: &'a dyn Executor,
    pub(super) dir: PathBuf,
    pub(super) id: String,
    owner: Option<String>,
    started: bool,
    stopping: bool,
}

fn copy_authored(from: &Path, to: &Path) -> Result<()> {
    mkdir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_authored(&entry.path(), &dest)?
        } else if entry.file_type()?.is_file() {
            fs::copy(entry.path(), dest)?;
        } else {
            return Err("invalid authored fixture".into());
        }
    }
    Ok(())
}
impl<'a> Fixture<'a> {
    pub(super) fn new(
        e: &'a Experiment,
        p: &'a Participant,
        i: usize,
        executor: &'a dyn Executor,
    ) -> Self {
        Self {
            e,
            p,
            executor,
            dir: e.output.join(format!("{}-{i}", p.name)),
            id: e.identity(p, i),
            owner: None,
            started: false,
            stopping: false,
        }
    }
    fn ownership(&self, owner: &str) -> Result<Value> {
        Ok(
            json!({"version":1,"run_id":self.id,"owner_id":owner,"project_name":format!("canary-bench-{owner}"),
            "output_path_sha256":format!("{:x}",Sha256::digest(self.e.output.canonicalize()?.as_os_str().as_encoded_bytes()))}),
        )
    }
    fn read_owner(&self) -> Result<String> {
        let read = || -> Result<String> {
            check_path(&self.dir)?;
            let mut bytes = Vec::new();
            checked_file(&self.dir.join(RECEIPT), true)?
                .take(4097)
                .read_to_end(&mut bytes)?;
            let rec: Value = serde_json::from_slice(&bytes)?;
            let owner = rec["owner_id"].as_str().ok_or(INVALID)?;
            if bytes.len() > 4096
                || !hex(owner, 32)
                || self.owner.as_ref().is_some_and(|v| v != owner)
                || rec != self.ownership(owner)?
            {
                return Err(INVALID.into());
            }
            Ok(owner.to_owned())
        };
        read().map_err(|_| INVALID.into())
    }
    fn compose(&self, owner: &str) -> Value {
        let path = |s: &str| self.dir.join(s).display().to_string();
        let socket = path("socket");
        let mut volumes = vec![
            format!("{}:/etc/canary-brain:ro", path("config")),
            format!("{socket}:{socket}"),
            format!(
                "{}:/canary/data-otservbr-global/world/otservbr.otbm:ro",
                self.e.world_map.display()
            ),
            format!("{}:/canary/key.pem:ro", path("qa-only.pem")),
        ];
        if self.e.fixture.join("authored").is_dir() {
            volumes.push(format!("{}:/canary/data/bot/authored", path("authored")))
        }
        let labels = json!({(OWNER):owner});
        json!({"services":{
            "database":{"image":self.e.database_image,"labels":labels,
                "environment":{"MARIADB_DATABASE":"canary","MARIADB_USER":"canary","MARIADB_PASSWORD":"${MARIADB_PASSWORD}","MARIADB_ROOT_PASSWORD":"${MARIADB_ROOT_PASSWORD}"},
                "volumes":[format!("{}:/var/lib/mysql",path("database")),format!("{}:/docker-entrypoint-initdb.d:ro",path("initdb"))],
                "healthcheck":{"test":["CMD","healthcheck.sh","--connect","--innodb_initialized"],"interval":"2s","timeout":"5s","retries":90}},
            "game":{"image":self.e.game_image,"labels":labels,"depends_on":{"database":{"condition":"service_healthy"}},
                "environment":{"MARIADB_PASSWORD":"${MARIADB_PASSWORD}","GAME_PUBLIC_IP":"127.0.0.1","BOT_PLAYERS_ONLINE":"1","CANARY_BRAIN_CONFIG":"/etc/canary-brain/server.json"},
                "volumes":volumes,
                "healthcheck":{"test":["CMD","python3","-c","import socket;socket.create_connection(('127.0.0.1',7173),2).close()"],"interval":"2s","timeout":"3s","retries":180,"start_period":"10s"}}},
            "networks":{"default":{"labels":labels}}})
    }
    pub(super) fn prepare(&mut self) -> Result<()> {
        mkdir(&self.dir)?;
        let owner = Uuid::new_v4().simple().to_string();
        let tmp = self.dir.join("compose-ownership.tmp");
        let mut f = OpenOptions::new()
            .create_new(true)
            .mode(0o600)
            .write(true)
            .open(&tmp)?;
        f.write_all(canonical(&self.ownership(&owner)?).as_bytes())?;
        f.sync_all()?;
        fs::rename(tmp, self.dir.join(RECEIPT))?;
        File::open(&self.dir)?.sync_all()?;
        self.owner = Some(owner.clone());
        for name in ["config", "socket", "database", "initdb"] {
            mkdir(&self.dir.join(name))?
        }
        let seed = self.dir.join("initdb");
        fs::set_permissions(&seed, fs::Permissions::from_mode(0o755))?;
        let sql = seed.join("01-fixture.sql");
        fs::copy(self.e.fixture.join("database.sql"), &sql)?;
        fs::set_permissions(sql, fs::Permissions::from_mode(0o644))?;
        let authored = self.e.fixture.join("authored");
        if authored.is_dir() {
            copy_authored(&authored, &self.dir.join("authored"))?
        }
        publish_json(
            &self.dir.join("config/server.json"),
            &json!({"mode":self.p.mode(),"bots":[self.e.bot_id],"autonomous_bot":self.e.bot_id,"keep_awake":true,"socket_directory":self.dir.join("socket")}),
        )?;
        let password =
            || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())[..48].to_owned();
        publish(
            &self.dir.join("database.env"),
            format!(
                "MARIADB_PASSWORD={}\nMARIADB_ROOT_PASSWORD={}\n",
                password(),
                password()
            )
            .as_bytes(),
        )?;
        publish_json(&self.dir.join("compose.json"), &self.compose(&owner))
    }
    fn metadata(&self, args: &[&str]) -> Result<String> {
        let (ok, out, _) = self
            .executor
            .command("docker", args, 20)
            .map_err(|_| INVALID)?;
        if !ok {
            return Err(INVALID.into());
        }
        Ok(out.trim().to_owned())
    }
    // Inspect the union, never just resources that already match both labels.
    fn inventory(&self, owner: &str) -> Result<bool> {
        let project = format!("canary-bench-{owner}");
        let mut any = false;
        for resource in ["container", "network", "volume"] {
            let mut filters = vec![
                format!("label={PROJECT}={project}"),
                format!("label={OWNER}={owner}"),
            ];
            if resource == "network" {
                filters.push(format!("name={project}_default"));
            }
            let mut ids = BTreeSet::new();
            for filter in filters {
                let mut args = vec![resource, "ls", "-q"];
                if resource == "container" {
                    args.push("-a")
                }
                args.extend(["--filter", &filter]);
                ids.extend(self.metadata(&args)?.split_whitespace().map(str::to_owned));
            }
            for id in ids {
                if id.starts_with('-') {
                    return Err(INVALID.into());
                }
                any = true;
                let field = if resource == "container" {
                    "{{json .Config.Labels}}"
                } else {
                    "{{json .Labels}}"
                };
                let labels: Value = serde_json::from_str(
                    &self.metadata(&[resource, "inspect", "--format", field, &id])?,
                )
                .map_err(|_| INVALID)?;
                if labels[PROJECT] != project || labels[OWNER] != owner {
                    return Err(INVALID.into());
                }
            }
        }
        Ok(any)
    }
    fn passwords(&self) -> Result<Vec<String>> {
        let mut data = String::new();
        checked_file(&self.dir.join("database.env"), true)?
            .take(512)
            .read_to_string(&mut data)?;
        let mut lines = data.lines();
        let mut values = Vec::new();
        for key in ["MARIADB_PASSWORD=", "MARIADB_ROOT_PASSWORD="] {
            let value = lines
                .next()
                .and_then(|v| v.strip_prefix(key))
                .ok_or(INVALID)?;
            if !hex(value, 48) {
                return Err(INVALID.into());
            }
            values.push(value.to_owned());
        }
        if lines.next().is_some() || data.len() >= 512 {
            return Err(INVALID.into());
        }
        Ok(values)
    }
    fn verify(&self) -> Result<String> {
        let owner = self.read_owner()?;
        // Rebuild the exact expected definition to reject added services, foreign
        // mounts, includes, external networks, unexpected shell commands or ports.
        if read_json(&self.dir.join("compose.json"))? != self.compose(&owner) {
            return Err(INVALID.into());
        }
        self.passwords()?;
        for name in [
            "config",
            "socket",
            "database",
            "initdb",
            "authored",
            "qa-only.pem",
        ] {
            if self.dir.join(name).is_symlink() {
                return Err(INVALID.into());
            }
        }
        self.inventory(&owner)?;
        Ok(format!("canary-bench-{owner}"))
    }
    fn log(&self, name: &str, details: &str) -> Result<()> {
        let mut details = details.to_owned();
        for secret in self.passwords()? {
            details = details.replace(&secret, "[redacted]");
        }
        let mut f = OpenOptions::new()
            .mode(0o600)
            .append(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join(name))?;
        let meta = f.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(INVALID.into());
        }
        writeln!(
            f,
            "{}",
            public_data(&Value::String(details))
                .as_str()
                .unwrap_or_default()
        )?;
        Ok(())
    }
    fn call(&self, args: &[&str], timeout: u32) -> Result<String> {
        let project = self.verify().map_err(|_| INVALID)?;
        let env = self.dir.join("database.env");
        let spec = self.dir.join("compose.json");
        let mut argv = vec![
            "compose",
            "--project-name",
            &project,
            "--env-file",
            env.to_str().ok_or(INVALID)?,
            "--file",
            spec.to_str().ok_or(INVALID)?,
        ];
        argv.extend_from_slice(args);
        let (ok, out, err) = self.executor.command("docker", &argv, timeout)?;
        if !ok {
            let _ = self.log("command-errors.log", &format!("{out}\n{err}"));
            return Err("isolated Docker operation failed".into());
        }
        Ok(out)
    }
    pub(super) fn database(&mut self) -> Result<()> {
        self.started = true;
        self.call(&["up", "-d", "--wait", "database"], 900)?;
        Ok(())
    }
    pub(super) fn character(&self) -> Result<Value> {
        let sql = format!(
            "SELECT id,level,experience,posx,posy,posz FROM players WHERE id={};",
            self.e.bot_id
        );
        let result = self.call(
            &[
                "exec",
                "-T",
                "database",
                "sh",
                "-c",
                r#"MYSQL_PWD="$MARIADB_PASSWORD" mariadb -u canary canary -N -e "$1""#,
                "sh",
                &sql,
            ],
            20,
        )?;
        let values = result
            .trim()
            .split('\t')
            .map(str::parse::<u64>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if values.len() != 6 || values[0] != self.e.bot_id {
            return Err("isolated character missing".into());
        }
        Ok(CHARACTER
            .into_iter()
            .zip(values)
            .map(|(name, v)| (name.to_owned(), json!(v)))
            .collect())
    }
    pub(super) fn game(&self) -> Result<()> {
        self.verify().map_err(|_| INVALID)?;
        let path = self.dir.join("qa-only.pem");
        if path.try_exists()?
            || !self
                .executor
                .command(
                    "openssl",
                    &["genrsa", "-out", path.to_str().ok_or(INVALID)?, "1024"],
                    20,
                )?
                .0
        {
            return Err("isolated game key setup failed".into());
        }
        self.call(&["up", "-d", "--wait", "game"], 900)?;
        Ok(())
    }
    fn running(&self) -> Result<bool> {
        Ok(!self
            .call(&["ps", "--status", "running", "--quiet", "game"], 20)?
            .trim()
            .is_empty())
    }
    pub(super) fn stop(&mut self) -> Result<()> {
        self.stopping = true;
        if self.running()? {
            self.call(&["kill", "-s", "SIGTERM", "game"], 20)?;
        }
        self.call(&["wait", "game"], 210)?;
        self.stopping = false;
        Ok(())
    }
    pub(super) fn close(&mut self) -> Result<()> {
        if !self.started {
            return Ok(());
        }
        let logs = self.call(
            &["logs", "--no-color", "--timestamps", "--tail", "2000"],
            30,
        );
        let _ = self.log(
            "services.log",
            logs.as_deref().unwrap_or("Service log capture unavailable"),
        );
        if self.stopping {
            return Err("final save pending; game and database retained".into());
        }
        if self.running()? {
            self.stop()?
        }
        self.call(&["down", "--remove-orphans", "--timeout", "180"], 240)?;
        if self.inventory(&self.read_owner()?)? {
            return Err("cleanup_unverified".into());
        }
        self.started = false;
        Ok(())
    }
    pub(super) fn recover(&mut self, expected: bool, unfinished: bool) -> Result<()> {
        check_path(&self.dir).map_err(|_| INVALID)?;
        let compose = self.dir.join("compose.json");
        let env = self.dir.join("database.env");
        let receipt = self.dir.join(RECEIPT);
        if receipt.is_symlink() || compose.is_symlink() || env.is_symlink() {
            return Err(INVALID.into());
        }
        if !receipt.try_exists()? {
            if expected {
                if unfinished
                    && (!self.dir.try_exists()?
                        || fs::read_dir(&self.dir)?
                            .all(|v| v.is_ok_and(|e| e.file_name() == "compose-ownership.tmp")))
                {
                    return Ok(());
                }
                return Err(INVALID.into());
            }
            if compose.is_file() && env.is_file() {
                let v = read_json(&compose).map_err(|_| INVALID)?;
                if v["networks"]["default"]["labels"].get(OWNER).is_some() {
                    return Err(INVALID.into());
                }
                return Err("legacy_cleanup_required".into());
            }
            return Ok(());
        }
        let owner = self.read_owner()?;
        self.owner = Some(owner.clone());
        if compose.is_file() && env.is_file() && (!unfinished || read_json(&compose).is_ok()) {
            self.started = true;
            return self.close();
        }
        if !unfinished || self.inventory(&owner)? {
            return Err(INVALID.into());
        }
        Ok(())
    }
}
