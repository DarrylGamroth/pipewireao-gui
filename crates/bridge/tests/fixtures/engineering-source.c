/* A private PipeWire core with a source that changes during a property write. */
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>

#include <pipewire/impl.h>
#include <pipewire/pipewire.h>
#include <spa/node/utils.h>
#include <spa/param/props.h>
#include <spa/pod/filter.h>

struct fixture {
    struct pw_main_loop *main_loop;
    struct pw_impl_node *implementation;
    struct spa_source *remove;
    struct spa_node node;
    struct spa_hook_list listeners;
    struct spa_param_info params[2];
    FILE *writes;
    bool change_metadata;
    bool written;
};

static void emit_info(struct fixture *fixture)
{
    struct spa_node_info info = SPA_NODE_INFO_INIT();
    info.change_mask = SPA_NODE_CHANGE_MASK_PARAMS;
    info.params = fixture->params;
    info.n_params = SPA_N_ELEMENTS(fixture->params);
    spa_node_emit_info(&fixture->listeners, &info);
}

static int add_listener(void *object, struct spa_hook *listener,
                        const struct spa_node_events *events, void *data)
{
    struct fixture *fixture = object;
    struct spa_hook_list saved;
    spa_hook_list_isolate(&fixture->listeners, &saved, listener, events, data);
    emit_info(fixture);
    spa_hook_list_join(&fixture->listeners, &saved);
    return 0;
}

static int enum_params(void *object, int sequence, uint32_t id, uint32_t start,
                       uint32_t count, const struct spa_pod *filter)
{
    struct fixture *fixture = object;
    uint8_t storage[512];
    uint8_t filtered[512];
    struct spa_pod_builder pod = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    struct spa_pod_builder output = SPA_POD_BUILDER_INIT(filtered, sizeof(filtered));
    struct spa_pod *parameter;

    if (start != 0 || count == 0)
        return 0;
    if (id == SPA_PARAM_PropInfo) {
        parameter = spa_pod_builder_add_object(&pod, SPA_TYPE_OBJECT_PropInfo, id,
            SPA_PROP_INFO_id, SPA_POD_Id(SPA_PROP_clockId),
            SPA_PROP_INFO_description, SPA_POD_String(fixture->written ? "Changed clock" : "Clock"),
            SPA_PROP_INFO_type, SPA_POD_String("monotonic"));
    } else if (id == SPA_PARAM_Props) {
        parameter = spa_pod_builder_add_object(&pod, SPA_TYPE_OBJECT_Props, id,
            SPA_PROP_clockId, SPA_POD_String("monotonic"));
    } else {
        return -ENOENT;
    }
    struct spa_result_node_params result = { .id = id, .index = 0, .next = 1 };
    if (spa_pod_filter(&output, &result.param, parameter, filter) >= 0)
        spa_node_emit_result(&fixture->listeners, sequence, 0, SPA_RESULT_TYPE_NODE_PARAMS, &result);
    return 0;
}

static void remove_node(void *data, uint64_t count)
{
    (void)count;
    struct fixture *fixture = data;
    pw_impl_node_destroy(fixture->implementation);
    fixture->implementation = NULL;
}

static int set_param(void *object, uint32_t id, uint32_t flags, const struct spa_pod *param)
{
    (void)flags;
    struct fixture *fixture = object;
    if (id != SPA_PARAM_Props || param == NULL)
        return -EINVAL;
    fputs("write\n", fixture->writes);
    fflush(fixture->writes);
    fixture->written = true;
    if (fixture->change_metadata) {
        fixture->params[0].flags ^= SPA_PARAM_INFO_SERIAL;
        emit_info(fixture);
    } else {
        /* Destroy from the core loop after set_param returns. */
        pw_loop_signal_event(pw_main_loop_get_loop(fixture->main_loop), fixture->remove);
    }
    return 0;
}

static const struct spa_node_methods methods = {
    SPA_VERSION_NODE_METHODS,
    .add_listener = add_listener,
    .enum_params = enum_params,
    .set_param = set_param,
};

static void quit(void *data, int signal_number)
{
    (void)signal_number;
    pw_main_loop_quit(data);
}

int main(int argc, char **argv)
{
    if (argc != 4 || (strcmp(argv[2], "metadata") && strcmp(argv[2], "remove")))
        return 2;
    pw_init(NULL, NULL);
    struct fixture fixture = {
        .change_metadata = strcmp(argv[2], "metadata") == 0,
        .writes = fopen(argv[3], "w"),
        .params = {
            { .id = SPA_PARAM_PropInfo, .flags = SPA_PARAM_INFO_READ },
            { .id = SPA_PARAM_Props, .flags = SPA_PARAM_INFO_READWRITE },
        },
    };
    if (!fixture.writes || !(fixture.main_loop = pw_main_loop_new(NULL)))
        return 1;
    struct pw_loop *loop = pw_main_loop_get_loop(fixture.main_loop);
    struct pw_context *context = pw_context_new(
        loop, pw_properties_new(PW_KEY_CONFIG_NAME, argv[1], NULL), 0);
    if (!context)
        return 1;

    spa_hook_list_init(&fixture.listeners);
    fixture.node.iface = SPA_INTERFACE_INIT(
        SPA_TYPE_INTERFACE_Node, SPA_VERSION_NODE, &methods, &fixture);
    fixture.remove = pw_loop_add_event(loop, remove_node, &fixture);
    fixture.implementation = pw_context_create_node(
        context, pw_properties_new(PW_KEY_NODE_NAME, "engineering-fault-node", NULL), 0);
    if (!fixture.remove || !fixture.implementation ||
        pw_impl_node_set_implementation(fixture.implementation, &fixture.node) < 0 ||
        pw_impl_node_register(fixture.implementation, NULL) < 0)
        return 1;

    pw_loop_add_signal(loop, SIGTERM, quit, fixture.main_loop);
    pw_main_loop_run(fixture.main_loop);
    pw_context_destroy(context);
    pw_main_loop_destroy(fixture.main_loop);
    fclose(fixture.writes);
    pw_deinit();
    return 0;
}
