/* Local developer fixture: load/destroy the module in this process, never remotely. */
#include <pipewire/pipewire.h>
#include <pipewire/impl-module.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

struct host {
    struct pw_main_loop *main_loop;
    struct pw_context *context;
    struct pw_impl_module *module;
    struct spa_hook module_listener;
    const char *module_name;
    const char *module_args;
    char command[64];
    size_t command_length;
    bool discard_line;
};

static void module_freed(void *data)
{
    struct host *host = data;
    spa_hook_remove(&host->module_listener);
    host->module = NULL;
}

static const struct pw_impl_module_events module_events = {
    PW_VERSION_IMPL_MODULE_EVENTS,
    .free = module_freed,
};

static void status(struct host *host)
{
    if (!host->module) {
        puts("UNLOADED");
        return;
    }
    const char *address = pw_properties_get(
        pw_impl_module_get_properties(host->module), "server.address");
    printf("LOADED %s\n", address ? address : "missing");
}

static bool command(struct host *host)
{
    if (strcmp(host->command, "load") == 0) {
        if (host->module) {
            puts("ALREADY_LOADED");
            return true;
        }
        host->module = pw_context_load_module(host->context,
            host->module_name, host->module_args, NULL);
        if (!host->module) {
            puts("LOAD_FAILED");
            return true;
        }
        pw_impl_module_add_listener(host->module, &host->module_listener,
            &module_events, host);
        status(host);
    } else if (strcmp(host->command, "unload") == 0) {
        if (host->module)
            pw_impl_module_destroy(host->module);
        puts("UNLOADED");
    } else if (strcmp(host->command, "status") == 0) {
        status(host);
    } else if (strcmp(host->command, "quit") == 0) {
        pw_main_loop_quit(host->main_loop);
        return false;
    }
    return true;
}

static void input_ready(void *data, int fd, uint32_t mask)
{
    struct host *host = data;
    char bytes[256];
    ssize_t count;

    if (!(mask & (SPA_IO_IN | SPA_IO_HUP))) {
        pw_main_loop_quit(host->main_loop);
        return;
    }
    /* Read once per readiness callback: stdin has no other reader, so this
     * bounded read cannot wait for more bytes. HUP is drained until read returns
     * zero, including multiple complete commands in the final write. */
    do {
        count = read(fd, bytes, sizeof(bytes));
    } while (count < 0 && errno == EINTR);
    if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
        return;
    if (count <= 0) {
        pw_main_loop_quit(host->main_loop);
        return;
    }
    for (ssize_t i = 0; i < count; ++i) {
        if (bytes[i] == '\n') {
            host->command[host->command_length] = '\0';
            bool keep_running = host->discard_line || command(host);
            host->command_length = 0;
            host->discard_line = false;
            if (!keep_running)
                return;
        } else if (!host->discard_line) {
            if (host->command_length == sizeof(host->command) - 1)
                host->discard_line = true;
            else
                host->command[host->command_length++] = bytes[i];
        }
    }
}

int main(int argc, char **argv)
{
    if (argc != 3)
        return 2;
    int result = 0;
    struct host host = { .module_name = argv[1], .module_args = argv[2] };
    struct spa_source *input = NULL;
    struct pw_loop *loop = NULL;

    pw_init(NULL, NULL);
    if (!pw_check_option("do-dlclose", "true")) {
        result = 5;
        goto done;
    }
    host.main_loop = pw_main_loop_new(NULL);
    if (!host.main_loop) {
        result = 3;
        goto done;
    }
    loop = pw_main_loop_get_loop(host.main_loop);
    host.context = pw_context_new(loop,
        pw_properties_new("config.name", "client.conf", NULL), 0);
    if (!host.context) {
        result = 4;
        goto done;
    }
    input = pw_loop_add_io(loop, STDIN_FILENO,
        SPA_IO_IN | SPA_IO_HUP | SPA_IO_ERR, false, input_ready, &host);
    if (!input) {
        result = 6;
        goto done;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    puts("HOST_READY");
    pw_main_loop_run(host.main_loop);

done:
    if (input)
        pw_loop_destroy_source(loop, input);
    if (host.module)
        pw_impl_module_destroy(host.module);
    if (host.context)
        pw_context_destroy(host.context);
    if (host.main_loop)
        pw_main_loop_destroy(host.main_loop);
    pw_deinit();
    return result;
}
