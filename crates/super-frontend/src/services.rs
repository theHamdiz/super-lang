//! What a program can touch outside of itself, in nine kinds that `#uses(…)` and the `uses` of a
//! dependency in `Pod.toml` name. `super_runtime::services` finds out what each function uses.

/// A set of services.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Services(u16);

/// The names with what they stand for, in the order in which they are listed.
pub const SERVICES: [(&str, &str); 9] = [
    ("files", "files, directories and SQLite databases"),
    ("net", "sockets, name lookups, servers and database servers"),
    (
        "env",
        "arguments, environment variables and the working directory",
    ),
    ("process", "other programs, signals and the end of this one"),
    ("clock", "the time, and waiting for it"),
    ("random", "random numbers of the system, new keys and salts"),
    (
        "console",
        "standard input and output, `print` and the terminal",
    ),
    ("screen", "windows, their input, and sound"),
    (
        "native",
        "C libraries, raw memory and `host.…` calls outside of the standard library",
    ),
];

impl Services {
    pub const NONE: Self = Self(0);
    pub const FILES: Self = Self(1);
    pub const NET: Self = Self(1 << 1);
    pub const ENV: Self = Self(1 << 2);
    pub const PROCESS: Self = Self(1 << 3);
    pub const CLOCK: Self = Self(1 << 4);
    pub const RANDOM: Self = Self(1 << 5);
    pub const CONSOLE: Self = Self(1 << 6);
    pub const SCREEN: Self = Self(1 << 7);
    pub const NATIVE: Self = Self(1 << 8);

    /// The service called `name`.
    pub fn named(name: &str) -> Option<Self> {
        let at = SERVICES.iter().position(|(known, _)| *known == name)?;
        Some(Self(1 << at))
    }

    pub const fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Those that `allowed` lacks.
    pub const fn beyond(self, allowed: Self) -> Self {
        Self(self.0 & !allowed.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// One set for each service in this one.
    pub fn each(self) -> impl Iterator<Item = Self> {
        (0..SERVICES.len())
            .map(|at| Self(1 << at))
            .filter(move |one| self.0 & one.0 != 0)
    }

    pub fn names(self) -> impl Iterator<Item = &'static str> {
        (SERVICES.iter().enumerate())
            .filter(move |(at, _)| self.0 & (1 << at) != 0)
            .map(|(_, (name, _))| *name)
    }

    /// `files, net`.
    pub fn list(self) -> String {
        self.names().collect::<Vec<_>>().join(", ")
    }

    /// What the host function `name`, such as `sys_tcp_connect`, touches.
    pub fn of_host(name: &str) -> Self {
        let Some(name) = name.strip_prefix("sys_") else {
            return match name {
                "print" | "println" => Self::CONSOLE,
                _ => Self::NONE,
            };
        };
        match name {
            "fd_local_addr" | "fd_peer_addr" => return Self::NET,
            // The end of a handle is no use of it, and whoever has one did something to get it.
            "fd_close" | "fd_close_after" | "fd_raw" => return Self::NONE,
            "exists" | "is_dir" | "is_file" | "is_link" | "list_dir" | "mkdir" | "mkdir_all"
            | "read_bytes" | "read_str" | "write_bytes" | "write_str" | "copy_file" | "remove"
            | "rename" | "metadata" | "mtime_unix" | "file_size" | "watch_dir_snapshot"
            | "mmap_file" | "mmap_named" | "mmap_sync" => return Self::FILES,
            "dns_lookup" | "net_poll2" => return Self::NET,
            // Reads `DATABASE_URL`.
            "db_url" => return Self::ENV,
            "args" | "cwd" | "chdir" | "temp_dir" | "env_all" | "env_get" | "env_set"
            | "wants_color" => return Self::ENV,
            "exit" | "pid" | "spawn_process" => return Self::PROCESS,
            "mono_ns" | "unix_ns" | "sleep_ms" | "sleep_ns" => return Self::CLOCK,
            "rand_bytes" | "argon2id_hash" | "bcrypt_hash" | "mlkem768_keygen"
            | "mlkem768_encaps" | "mldsa65_keygen" | "mldsa65_sign" | "hybrid_kem_keygen"
            | "hybrid_kem_encaps" | "hbs_keygen" | "sign_new" | "sign" => return Self::RANDOM,
            "isatty_fd" | "tui_plain" => return Self::CONSOLE,
            "tui_diff" => return Self::NONE,
            "framebuffer_clear" => return Self::SCREEN,
            _ => {}
        }
        match name.split('_').next().unwrap_or(name) {
            "fd" | "sqlite" => Self::FILES,
            // Either kind of handle can be in it.
            "iouring" | "epoll" | "poll" => Self::FILES.and(Self::NET),
            "tcp" | "udp" | "tls" | "srv" | "socket" | "conn" | "pg" | "mysql" | "clickhouse" => {
                Self::NET
            }
            "child" | "signal" => Self::PROCESS,
            "stdin" | "stdout" | "stderr" | "stdio" | "term" => Self::CONSOLE,
            "gui" | "window" | "audio" => Self::SCREEN,
            "ffi" | "mem" | "mmap" => Self::NATIVE,
            _ => Self::NONE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_sets_agree() {
        for (name, _) in SERVICES {
            let one = Services::named(name).unwrap();
            assert_eq!(one.list(), name);
            assert_eq!(one.each().collect::<Vec<_>>(), [one]);
        }
        assert_eq!(Services::named("database"), None);
        assert_eq!(Services::named("native"), Some(Services::NATIVE));
        let two = Services::NET.and(Services::FILES);
        assert_eq!(two.list(), "files, net");
        assert_eq!(two.beyond(Services::FILES), Services::NET);
        assert!(two.beyond(two).is_empty());
    }

    #[test]
    fn host_functions_have_their_services() {
        for (name, services) in [
            ("sys_tcp_connect", Services::NET),
            ("sys_fd_write", Services::FILES),
            ("sys_fd_close", Services::NONE),
            ("sys_sqlite_open", Services::FILES),
            ("sys_poll_wait", Services::FILES.and(Services::NET)),
            ("sys_unix_ns", Services::CLOCK),
            ("sys_sha256", Services::NONE),
            ("sys_mem_store", Services::NATIVE),
            ("print", Services::CONSOLE),
        ] {
            assert_eq!(Services::of_host(name), services, "{name}");
        }
    }
}
