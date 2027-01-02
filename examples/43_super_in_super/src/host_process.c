// The host: programs that run beside this one. Nothing reads their output but the functions here, so whoever waits for
// a program reads what it writes meanwhile.

#ifndef _WIN32
#include <sys/resource.h>
#endif
#ifdef __linux__
#include <sys/syscall.h>
#endif

// So much output waits for its reader; a program that writes more waits.
enum { UNREAD_LIMIT = 1 << 20 };

typedef struct {
    // -1 when it has ended or is no pipe.
    int file;
    bool is_pipe;
    // Bytes, of which `from` were read and so many of the others hold no end of a line.
    V came;
    int64_t from, searched, limit;
} Output;

typedef struct Child {
    struct Child *next;
    int64_t id, started;
    pid_t pid;
    int input;
    Output outputs[2];
    // `lingers`: it has ended and keeps its number, so that a signal still reaches the programs in its group.
    bool own_group, is_over, lingers, is_closed;
    int64_t code, signal, user, system, wall, peak;
} Child;

static Child *children;

static int64_t end_of(int64_t milliseconds) {
    int64_t delay;
    return milliseconds < 0 || ckd_mul(&delay, milliseconds, (int64_t)1000000) ? INT64_MAX : time_after(delay);
}

static int64_t nanoseconds_in(struct timeval t) { return (int64_t)t.tv_sec * 1000000000 + (int64_t)t.tv_usec * 1000; }

static void note_end(Child *c, bool has_exited, int number, const struct rusage *used) {
    c->is_over = true;
    c->code = has_exited ? number : -1;
    c->signal = has_exited ? 0 : number;
    c->user = nanoseconds_in(used->ru_utime);
    c->system = nanoseconds_in(used->ru_stime);
#ifdef __APPLE__
    c->peak = used->ru_maxrss / 1024;
#else
    c->peak = used->ru_maxrss;
#endif
    c->wall = clock_now() - c->started;
}

static bool look_for_end(Child *c) {
    if (c->is_over) return true;
    struct rusage used = {};
#ifdef __linux__
    if (c->own_group) {
        siginfo_t info = {};
        // The C library has no function for the fifth argument.
        long done = syscall(SYS_waitid, P_PID, c->pid, &info, WEXITED | WNOWAIT | WNOHANG, &used);
        if (!done && !info.si_signo || done && errno == EINTR) return false;
        // Without a child to wait for, because its end is ignored, `wait4` says so too.
        if (!done) {
            note_end(c, info.si_code == CLD_EXITED, info.si_status, &used);
            c->lingers = true;
            return true;
        }
    }
#endif
#ifdef __APPLE__
    if (c->own_group) {
        siginfo_t info = {};
        int done = waitid(P_PID, (id_t)c->pid, &info, WEXITED | WNOWAIT | WNOHANG);
        bool has_ended = !done && (info.si_code == CLD_EXITED || info.si_code == CLD_KILLED || info.si_code == CLD_DUMPED);
        if (!done && !has_ended || done && errno == EINTR) return false;
        // The number is kept only for others in the group: signal 0 asks for them, and ended ones do not count.
        if (has_ended && kill(-c->pid, 0) == 0) {
            struct rusage_info_v0 spent = {};
            mach_timebase_info_data_t unit = {};
            proc_pid_rusage(c->pid, RUSAGE_INFO_V0, (rusage_info_t *)&spent);
            mach_timebase_info(&unit);
            // `waitid` does not say which signal it was; what is known of the ended program does.
            struct proc_bsdinfo about = {};
            int status = 0;
            if (proc_pidinfo(c->pid, PROC_PIDTBSDINFO, 1, &about, sizeof about) == sizeof about) status = (int)about.pbi_xstatus;
            bool exited = info.si_code == CLD_EXITED;
            note_end(c, exited, !exited && WIFSIGNALED(status) ? WTERMSIG(status) : info.si_status, &used);
            c->user = (int64_t)((unsigned __int128)spent.ri_user_time * unit.numer / unit.denom);
            c->system = (int64_t)((unsigned __int128)spent.ri_system_time * unit.numer / unit.denom);
            c->lingers = true;
            return true;
        }
    }
#endif
    int status = 0;
#ifdef _WIN32
    c->lingers = c->own_group;
    pid_t found = wait4(c->pid, &status, c->lingers ? WNOHANG | WNOWAIT : WNOHANG, &used);
#else
    pid_t found = wait4(c->pid, &status, WNOHANG, &used);
#endif
    if (found == 0 || found < 0 && errno == EINTR) return false;
    note_end(c, found > 0 && WIFEXITED(status), found < 0 ? 0 : WIFEXITED(status) ? WEXITSTATUS(status) : WTERMSIG(status), &used);
    return true;
}

static int64_t unread(const Output *o) { return AS(Bytes, o->came)->len - o->from; }

// Reads what there is now, at most up to the limit.
static void fill(Output *o) {
    while (o->file >= 0 && unread(o) < o->limit) {
        struct pollfd file = {o->file, POLLIN, 0};
        if (poll(&file, 1, 0) <= 0) return;
        Bytes *b = own_bytes(&o->came, 1 << 16);
        ssize_t got = read(o->file, b->items + b->len, 1 << 16);
        if (got < 0 && errno == EINTR) continue;
        if (got > 0) b->len += got;
        else close(o->file), o->file = -1;
    }
}

static void fill_both(Child *c) { fill(&c->outputs[0]), fill(&c->outputs[1]); }

// Until the child writes something, or for a moment if there is a `pause`: nothing tells that a program has ended, so
// one has to look again and again. False if the time is over.
static bool await_child(Child *c, int64_t end, int64_t *pause) {
    struct pollfd files[2];
    int count = 0;
    for (int i = 0; i < 2; i++) if (c->outputs[i].file >= 0 && unread(&c->outputs[i]) < c->outputs[i].limit) files[count++] = (struct pollfd){c->outputs[i].file, POLLIN, 0};
    if (!pause) return await_files(files, count, end);
    int64_t next = clock_now() + *pause;
    if (*pause < 2000000) *pause *= 2;
    await_files(files, count, next < end ? next : end);
    return clock_now() < end;
}

static void forget_ended(void) {
    for (Child **at = &children; *at;) {
        Child *c = *at;
        if (!c->is_closed || !look_for_end(c)) {
            at = &c->next;
            continue;
        }
        if (c->lingers) waitpid(c->pid, nullptr, WNOHANG);
        *at = c->next;
        free(c);
    }
}

static Child *child_of(V id) {
    for (Child *c = children; c; c = c->next) if (c->id == whole(id) && !c->is_closed) return c;
    return nullptr;
}

static V no_child(void) { return problem("", "the child process is closed"); }

// The words of a command, which are texts from now on.
static const char **words_of(const char *name, V *args) {
    int64_t len = is_absent(*args) ? 0 : element_count(*args);
    V texts = array_with_room(len, len);
    const char **words = room_for(nullptr, (size_t)(len + 2) * sizeof(char *));
    words[0] = name;
    for (int64_t i = 0; i < len; i++) {
        V word = common_display(element(*args, i));
        AS(Array, texts)->items[i] = word;
        words[i + 1] = AS(Text, word)->bytes;
    }
    words[len + 1] = nullptr;
    assign(args, texts);
    return words;
}

#ifdef _WIN32

static Line variables_for(V env, bool only_these) {
    Variables all = only_these ? (Variables){} : our_variables();
    // A server's worker is told what it is through these; programs that it starts are not workers.
    set_in(&all, "SUPER_HTTP_WORKER", nullptr), set_in(&all, "SUPER_HTTP_SOCKETS", nullptr);
    Map *m = env.tag == T_MAP ? AS(Map, env) : nullptr;
    for (int64_t i = 0; m && i < m->len; i++) {
        V value = display(m->entries[i].value);
        set_in(&all, AS(Text, m->entries[i].key)->bytes, AS(Text, value)->bytes);
        drop(value);
    }
    return block_of(&all);
}

#else

static void set_variables(V env, bool only_these) {
    if (only_these) clearenv();
    // A server's worker is told what it is through these; programs that it starts are not workers.
    unsetenv("SUPER_HTTP_WORKER"), unsetenv("SUPER_HTTP_SOCKETS");
    Map *m = env.tag == T_MAP ? AS(Map, env) : nullptr;
    for (int64_t i = 0; m && i < m->len; i++) setenv(AS(Text, m->entries[i].key)->bytes, AS(Text, display(m->entries[i].value))->bytes, 1);
}

#endif

// Where a stream leads: 0 nowhere, 1 to that of this program, 2 to a pipe, 3 to where the output leads.
typedef struct { int streams[3]; bool only_these, own_group; } How;

// Starts a program. The result is what the system says about its error, or 0.
static int begin(Child *c, const char **words, const char *where, V env, How how) {
    int pipes[3][2], fault[2], given[3];
    for (int i = 0; i < 3; i++) {
        pipes[i][0] = pipes[i][1] = -1;
        if (how.streams[i] == 2 && pipe2(pipes[i], O_CLOEXEC)) return errno;
    }
    if (pipe2(fault, O_CLOEXEC)) return errno;
    int nothing = open("/dev/null", O_RDWR | O_CLOEXEC);
    for (int i = 0; i < 3; i++) given[i] = how.streams[i] == 1 ? i : how.streams[i] == 2 ? pipes[i][i ? 1 : 0] : how.streams[i] == 3 ? given[1] : nothing;
    send_printed();
    c->started = clock_now();
#ifdef _WIN32
    Line variables = variables_for(env, how.only_these);
    c->pid = start_program(words, where, given, how.own_group, false, variables.text);
    free(variables.text);
#else
    c->pid = fork();
    if (c->pid == 0) {
        // None of these may be overwritten before it is used.
        for (int i = 0; i < 3; i++) given[i] = fcntl(given[i], F_DUPFD, 3);
        for (int i = 0; i < 3; i++) dup2(given[i], i), close(given[i]);
        if (how.own_group) setpgid(0, 0);
        signal(SIGPIPE, SIG_DFL);
        set_variables(env, how.only_these);
        if (!*where || chdir(where) == 0) execvp(words[0], (char **)words);
        int why = errno;
        write_all(fault[1], (char *)&why, sizeof why);
        _exit(127);
    }
#endif
    int why = c->pid < 0 ? errno : 0;
    close(fault[1]), close(nothing);
    for (int i = 0; i < 3; i++) if (how.streams[i] == 2) close(pipes[i][i ? 1 : 0]);
    if (c->pid > 0 && read(fault[0], &why, sizeof why) != sizeof why) why = 0;
    close(fault[0]);
    if (why) {
        for (int i = 0; i < 3; i++) if (how.streams[i] == 2) close(pipes[i][i ? 0 : 1]);
        if (c->pid > 0) waitpid(c->pid, nullptr, 0);
        return why;
    }
    c->input = pipes[0][1];
    c->own_group = how.own_group;
    if (c->input >= 0) fcntl(c->input, F_SETFL, O_NONBLOCK);
    for (int i = 0; i < 2; i++) c->outputs[i] = (Output){.file = pipes[i + 1][0], .is_pipe = how.streams[i + 1] == 2, .came = bytes_of(nullptr, 0), .limit = UNREAD_LIMIT};
    return 0;
}

// The error says which of the program and the directory is missing.
static V not_started(const char *name, const char *where, int why) {
    struct stat info;
    if (why != ENOENT || !*where || stat(where, &info) == 0 && S_ISDIR(info.st_mode)) {
#ifdef _WIN32
        if (why == ENOENT) return problem(name, "program not found");
        if (why == EILSEQ) return problem(name, "batch file arguments are invalid");
#endif
        return fault(name, why);
    }
    V message = text_from(name);
    add_c(&message, ": there is no directory `"), add_c(&message, where), add_c(&message, "`");
    return failure(message);
}

// Writes `data` to the input of `c`, whose output is read meanwhile. False if nobody reads it any more.
static bool feed(Child *c, const unsigned char *data, int64_t len) {
    while (len > 0) {
        ssize_t done = c->input < 0 ? -1 : write(c->input, data, (size_t)len);
        if (done >= 0) {
            data += done, len -= done;
            continue;
        }
        if (c->input < 0 || errno != EAGAIN && errno != EINTR) return false;
        fill_both(c);
        struct pollfd files[3] = {{c->input, POLLOUT, 0}};
        int count = 1;
        for (int i = 0; i < 2; i++) if (c->outputs[i].file >= 0 && unread(&c->outputs[i]) < c->outputs[i].limit) files[count++] = (struct pollfd){c->outputs[i].file, POLLIN, 0};
        await_files(files, count, INT64_MAX);
    }
    return true;
}

static void end_input(Child *c) {
    if (c->input >= 0) close(c->input);
    c->input = -1;
}

// Starts a program without a shell, feeds and reads it, and waits for its end.
LOCAL V host_sys_spawn_process(V command, V args, V input, V cwd, V env) {
    const char *name = as_text(command)->bytes, *where = as_text(cwd)->bytes;
    const char **words = words_of(name, &args);
    V data = input.tag == T_NONE ? text_of("", 0) : payload(input);
    Child c = {};
    int why = begin(&c, words, where, env, (How){.streams = {length(data) ? 2 : 0, 2, 2}});
    V result;
    if (why) {
        result = not_started(name, where, why);
    } else {
        for (int i = 0; i < 2; i++) c.outputs[i].limit = INT64_MAX;
        // It may end without reading all of its input.
        feed(&c, bytes_in(data), length(data));
        end_input(&c);
        while (c.outputs[0].file >= 0 || c.outputs[1].file >= 0) await_child(&c, INT64_MAX, nullptr), fill_both(&c);
        for (int64_t pause = 50000; !look_for_end(&c);) await_child(&c, INT64_MAX, &pause);
        V texts[2];
        for (int i = 0; i < 2; i++) {
            texts[i] = text_of_bytes(AS(Bytes, c.outputs[i].came)->items, AS(Bytes, c.outputs[i].came)->len);
            drop(c.outputs[i].came);
        }
        result = map(3, (V[]){text_from("status"), INT(c.signal ? 128 + c.signal : c.code), text_from("stdout"), texts[0], text_from("stderr"), texts[1]});
    }
    free(words);
    drop(command), drop(args), drop(data), drop(cwd), drop(env);
    return result;
}

// `only_these`: the program gets the variables in `env` and no others.
LOCAL V host_sys_child_start(V command, V args, V cwd, V env, V only_these, V input, V output, V errors, V group) {
    static int64_t count;
    const char *name = as_text(command)->bytes, *where = as_text(cwd)->bytes;
    const char **words = words_of(name, &args);
    Child *c = room_for(nullptr, sizeof(Child));
    *c = (Child){.id = ++count};
    How how = {{(int)whole(input), (int)whole(output), (int)whole(errors)}, truth(only_these), truth(group)};
    int why = begin(c, words, where, env, how);
    V result = why ? not_started(name, where, why) : INT(c->id);
    if (why) {
        free(c);
    } else {
        forget_ended();
        c->next = children;
        children = c;
    }
    free(words);
    drop(command), drop(args), drop(cwd), drop(env);
    return result;
}

LOCAL V host_sys_child_pid(V id) {
    Child *c = child_of(id);
    return c ? INT(c->pid) : no_child();
}

LOCAL V host_sys_child_write(V id, V input) {
    V data = payload(input);
    Child *c = child_of(id);
    V result = !c ? no_child() : c->input < 0 ? problem("", "the input of the child is closed") : BOOL(true);
    if (result.tag == T_BOOL && !feed(c, bytes_in(data), length(data))) result = fault("", errno);
    drop(data);
    return result;
}

LOCAL V host_sys_child_end_input(V id) {
    Child *c = child_of(id);
    if (!c) return no_child();
    bool was_open = c->input >= 0;
    end_input(c);
    return BOOL(was_open);
}

// How many bytes a read gives now, or -1 if it has to wait. `max` is 0 for a line, and below 0 for all up to the end.
static int64_t readable(Output *o, int64_t max) {
    int64_t len = unread(o);
    const unsigned char *data = AS(Bytes, o->came)->items + o->from;
    if (max > 0) return len ? (len < max ? len : max) : o->file < 0 ? 0 : -1;
    if (max < 0) {
        o->limit = INT64_MAX;
        return o->file < 0 ? len : -1;
    }
    const unsigned char *end = memchr(data + o->searched, '\n', (size_t)(len - o->searched));
    if (end) return end - data + 1;
    o->searched = len;
    if (len >= o->limit) o->limit = len * 2;
    return o->file < 0 ? len : -1;
}

static V read_now(Output *o, int64_t len) {
    V data = bytes_of(AS(Bytes, o->came)->items + o->from, len);
    o->from += len;
    o->searched = 0;
    if (o->limit < INT64_MAX) o->limit = UNREAD_LIMIT;
    // What was read is taken away now and then, not each time.
    Bytes *b = own_bytes(&o->came, 0);
    if (o->from > b->len / 2) {
        b->len -= o->from;
        memmove(b->items, b->items + o->from, (size_t)b->len);
        o->from = 0;
    }
    return data;
}

LOCAL V host_sys_child_read(V id, V which, V max, V limit) {
    Child *c = child_of(id);
    if (!c) return no_child();
    Output *o = &c->outputs[whole(which) != 0];
    if (!o->is_pipe) return problem("", "that output is not a pipe");
    int64_t end = end_of(whole(limit)), len;
    bool is_late = false;
    while ((len = readable(o, whole(max))) < 0) {
        int64_t before = unread(o);
        fill_both(c);
        if (unread(o) > before || o->file < 0) continue;
        if (is_late) return NONE;
        is_late = !await_child(c, end, nullptr);
        // Another task may have closed it.
        if (!(c = child_of(id))) return no_child();
        o = &c->outputs[whole(which) != 0];
    }
    return read_now(o, len);
}

LOCAL V host_sys_child_wait(V id, V limit) {
    int64_t end = end_of(whole(limit)), pause = 50000;
    Child *c;
    for (bool is_late = false; (c = child_of(id)); is_late = !await_child(c, end, &pause)) {
        fill_both(c);
        if (look_for_end(c)) break;
        if (is_late) return NONE;
    }
    if (!c) return no_child();
    return map(6, (V[]){text_from("code"), INT(c->code), text_from("signal"), INT(c->signal), text_from("user_ns"), INT(c->user), text_from("system_ns"), INT(c->system), text_from("wall_ns"), INT(c->wall), text_from("peak_kib"), INT(c->peak)});
}

// Does a program run in the group of `leader`, which has ended? A signal reaches ended programs too.
static bool has_others(pid_t leader) {
#if defined __APPLE__ || defined _WIN32
    return kill(-leader, 0) == 0;
#endif
    DIR *all = opendir("/proc");
    if (!all) return true;
    bool found = false;
    for (struct dirent *entry; !found && (entry = readdir(all));) {
        char path[300], text[1024];
        snprintf(path, sizeof path, "/proc/%s/stat", entry->d_name);
        int file = entry->d_name[0] >= '0' && entry->d_name[0] <= '9' ? open(path, O_RDONLY | O_CLOEXEC) : -1;
        if (file < 0) continue;
        ssize_t len = read(file, text, sizeof text - 1);
        close(file);
        text[len > 0 ? len : 0] = 0;
        // The name of the program, in parentheses, may hold anything.
        char *fields = strrchr(text, ')'), state;
        int parent, group;
        found = fields && sscanf(fields + 1, " %c %d %d", &state, &parent, &group) == 3 && state != 'Z' && state != 'X' && group == leader;
    }
    closedir(all);
    return found;
}

// Gives whether the child was still there.
LOCAL V host_sys_child_signal(V id, V number) {
    Child *c = child_of(id);
    if (!c) return no_child();
    if (look_for_end(c) && !(c->lingers && has_others(c->pid))) return BOOL(false);
    if (kill(c->own_group ? -c->pid : c->pid, (int)whole(number)) == 0) return BOOL(true);
    // macOS says EPERM of a group in which every program has ended.
    return errno == ESRCH || errno == EPERM && c->own_group && look_for_end(c) ? BOOL(false) : fault("", errno);
}

// The program itself goes on.
LOCAL V host_sys_child_close(V id) {
    Child *c = child_of(id);
    if (!c) return BOOL(false);
    end_input(c);
    for (int i = 0; i < 2; i++) {
        if (c->outputs[i].file >= 0) close(c->outputs[i].file);
        clear(&c->outputs[i].came);
    }
    c->is_closed = true;
    forget_ended();
    return BOOL(true);
}
