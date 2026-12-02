/* SPDX-License-Identifier: MIT */
/* Test-only adaptation of the maintained independent-record queue peer.
 * Transport, ownership and payload checks remain in QUEUE_TEST_SOURCE. */
#include <pipewire/pipewire.h>
#include <spa/buffer/meta.h>
#include <spa/param/buffers.h>
#include <spa/pod/builder.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool fixture_case(const char *name)
{
    const char *selected = getenv("GUI_QUEUE_CASE");
    return selected != NULL && strcmp(selected, name) == 0;
}
static uint32_t fixture_payload_sequence(uint32_t publication)
{
    return fixture_case("republication") ? (publication - 1) / 2 + 1 : publication;
}
static uint64_t fixture_acquisition_sequence(uint32_t publication)
{
    uint64_t sequence = fixture_payload_sequence(publication);
    return fixture_case("fullwidth") || fixture_case("republication")
        ? UINT64_MAX - 64 + sequence : sequence;
}
static int64_t fixture_exposure_start(int64_t publication_pts)
{
    return (int64_t)fixture_payload_sequence((uint32_t)(publication_pts / 2000000)) * 2000000;
}
static uint32_t fixture_optical(uint32_t publication)
{
    uint32_t sequence = fixture_payload_sequence(publication);
    return fixture_case("classifications") || fixture_case("republication")
        ? (sequence - 1) % 4 : sequence % 4;
}
static uint32_t fixture_trigger(uint32_t publication)
{
    uint32_t sequence = fixture_payload_sequence(publication);
    return fixture_case("classifications") || fixture_case("republication")
        ? (sequence - 1) / 4 % 4 : sequence % 2 ? SPA_META_TRIGGER_HIGH : SPA_META_TRIGGER_LOW;
}
static uint32_t fixture_record_size(uint32_t type, bool producer)
{
    uint32_t size = spa_meta_record_size(type);
    return fixture_case("malformed-layout") && producer && type == SPA_META_AcquisitionIdentity
        ? size - 8 : size;
}
static struct pw_stream *fixture_stream_new(struct pw_core *core,
        const char *name, struct pw_properties *props)
{
    if (strcmp(name, "test.remote-queue-producer") == 0 || strcmp(name, "test.cold-required-producer-2") == 0) {
        pw_properties_set(props, PW_KEY_MEDIA_CLASS, "Data/Source");
        pw_properties_set(props, PW_KEY_MEDIA_NAME,
            strcmp(name, "test.remote-queue-producer") == 0 ? "test-producer" : "test-producer-2");
    }
    return pw_stream_new(core, name, props);
}
static int fixture_stream_connect(struct pw_stream *stream, enum pw_direction direction,
        uint32_t target, enum pw_stream_flags flags, const struct spa_pod **params, uint32_t count)
{
    if (!fixture_case("cold-required"))
        return pw_stream_connect(stream, direction, target, flags, params, count);
    uint64_t storage[512];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *declared[16];
    if (count > 10) return -EINVAL;
    memcpy(declared, params, count * sizeof(*params));
    declared[count++] = spa_pod_builder_add_object(&builder, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
        SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
        SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)),
        SPA_PARAM_META_required, SPA_POD_Bool(true));
    for (uint32_t type = SPA_META_AcquisitionIdentity; type <= SPA_META_ElectricalTrigger; type++)
        declared[count++] = spa_pod_builder_add_object(&builder, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
            SPA_PARAM_META_type, SPA_POD_Id(type), SPA_PARAM_META_size, SPA_POD_Int(spa_meta_record_size(type)),
            SPA_PARAM_META_required, SPA_POD_Bool(true));
    return pw_stream_connect(stream, direction, target, flags, declared, count);
}

static int fixture_queue_buffer(struct pw_stream *stream, struct pw_buffer *buffer)
{
    if (strcmp(pw_stream_get_name(stream), "test.remote-queue-producer") == 0 ||
            strcmp(pw_stream_get_name(stream), "test.cold-required-producer-2") == 0) {
        struct spa_meta_header *header = spa_buffer_find_meta_data(buffer->buffer,
            SPA_META_Header, sizeof(*header));
        if (header != NULL && header->seq != 0) {
            struct spa_meta_acquisition_identity *identity = spa_buffer_find_meta_data(buffer->buffer,
                SPA_META_AcquisitionIdentity, sizeof(*identity));
            struct spa_meta_exposure_timing *timing = spa_buffer_find_meta_data(buffer->buffer,
                SPA_META_ExposureTiming, sizeof(*timing));
            struct spa_meta_absolute_time *absolute = spa_buffer_find_meta_data(buffer->buffer,
                SPA_META_AbsoluteTime, sizeof(*absolute));
            struct spa_meta_optical_chopping *optical = spa_buffer_find_meta_data(buffer->buffer,
                SPA_META_OpticalChopping, sizeof(*optical));
            struct spa_meta_electrical_trigger *trigger = spa_buffer_find_meta_data(buffer->buffer,
                SPA_META_ElectricalTrigger, sizeof(*trigger));
            uint32_t publication = (uint32_t)header->seq;
            if (identity != NULL) identity->sequence = fixture_acquisition_sequence(publication);
            if (timing != NULL) timing->start_nsec = fixture_exposure_start(header->pts);
            if (absolute != NULL) {
                uint32_t acquisition = fixture_payload_sequence(publication);
                absolute->events[0].nanoseconds = acquisition;
                absolute->events[0].clock = acquisition % 2 ? SPA_META_CLOCK_REALTIME : SPA_META_CLOCK_TAI;
            }
            if (optical != NULL) optical->classification = fixture_optical(publication);
            if (trigger != NULL) trigger->classification = fixture_trigger(publication);
            if (publication >= 32) {
                if (fixture_case("invalid-identity") && identity != NULL) identity->reserved = 1;
                if (fixture_case("invalid-classification") && trigger != NULL)
                    trigger->classification = SPA_META_TRIGGER_MIXED + 1;
                if (fixture_case("invalid-absolute") && absolute != NULL)
                    absolute->events[0].nanoseconds = 1000000000;
                if (fixture_case("recycle-invalid")) {
                    if (optical != NULL) memset(optical, 0, sizeof(*optical));
                    if (trigger != NULL) memset(trigger, 0, sizeof(*trigger));
                }
            }
            /* Log immutable source facts only. Busy, SyncTimeline and feature
             * payloads belong to their transport pool and are never inspected. */
            for (uint32_t j = 0; j < buffer->buffer->n_metas; j++) {
                const struct spa_meta *record = &buffer->buffer->metas[j];
                if (spa_meta_type_is_transport_owned(record->type)) continue;
                char hex[SPA_META_MAX_BYTES * 2 + 1] = { 0 };
                if (record->size <= SPA_META_MAX_BYTES)
                    for (uint32_t i = 0; i < record->size; i++)
                        snprintf(hex + i * 2, 3, "%02x", ((const uint8_t *)record->data)[i]);
                printf("GUI_METADATA %llu %u %s\n", (unsigned long long)header->seq, record->type, hex);
            }
            fflush(stdout);
        }
    }
    return pw_stream_queue_buffer(stream, buffer);
}
#define pw_stream_new fixture_stream_new
#define pw_stream_queue_buffer fixture_queue_buffer
#define pw_stream_connect fixture_stream_connect
#define main fixture_peer_main
#include QUEUE_TEST_SOURCE
#undef main
#undef pw_stream_connect
#undef pw_stream_queue_buffer
#undef pw_stream_new

/* Two cold standalone sources: the GUI is the only party allowed to create
 * consumer links or allocate their pools. Reuse the maintained producer callback
 * and required metadata declarations; create no required/native observer peers. */
static int fixture_cold_producers(const char *remote)
{
    struct test_data data = { .metadata_records = true };
    pw_init(NULL, NULL);
    data.main_loop = pw_main_loop_new(NULL);
    CHECK(data.main_loop != NULL);
    data.context = pw_context_new(pw_main_loop_get_loop(data.main_loop), NULL, 0);
    CHECK(data.context != NULL);
    data.core = pw_context_connect(data.context, pw_properties_new(PW_KEY_REMOTE_NAME, remote, NULL), 0);
    CHECK(data.core != NULL);
    pw_core_add_listener(data.core, &data.core_listener, &core_events, &data);
    create_endpoint(&data, &data.producer, "test.remote-queue-producer", PW_DIRECTION_OUTPUT, &producer_events);
    create_endpoint(&data, &data.observer, "test.cold-required-producer-2", PW_DIRECTION_OUTPUT, &producer_events);
    pw_loop_enter(pw_main_loop_get_loop(data.main_loop));
    sync_core(&data);
    CHECK(data.producer.buffers == 0 && data.observer.buffers == 0);
    puts("COLD_READY producer_count=2 native_consumers=0 buffers=0/0");
    fflush(stdout);
    uint64_t deadline = monotonic_nsec() + 12u * SPA_NSEC_PER_SEC;
    uint64_t next = monotonic_nsec();
    struct endpoint *sources[] = { &data.producer, &data.observer };
    while (monotonic_nsec() < deadline) {
        uint64_t now = monotonic_nsec();
        if (now >= next) {
            for (uint32_t i = 0; i < 2; i++) {
                struct endpoint *source = sources[i];
                if (atomic_load(&source->state) == PW_STREAM_STATE_STREAMING &&
                    atomic_load(&source->publications) < SAMPLE_COUNT && atomic_load(&source->requested) == 0)
                    atomic_fetch_add_explicit(&source->requested, 1, memory_order_release);
            }
            next = now + SPA_NSEC_PER_SEC / 10u;
        }
        for (uint32_t i = 0; i < 2; i++)
            if (atomic_load(&sources[i]->state) == PW_STREAM_STATE_STREAMING)
                CHECK(pw_stream_trigger_process(sources[i]->stream) >= 0);
        iterate_main_loop(&data);
    }
    bool passed = atomic_load(&data.producer.publications) >= 8 &&
        atomic_load(&data.observer.publications) >= 8 &&
        atomic_load(&data.producer.errors) == 0 && atomic_load(&data.observer.errors) == 0;
    printf("COLD_RESULT publications=%u/%u native_consumers=0 result=%s\n",
        atomic_load(&data.producer.publications), atomic_load(&data.observer.publications), passed ? "pass" : "fail");
    pw_stream_destroy(data.observer.stream);
    pw_stream_destroy(data.producer.stream);
    pw_loop_leave(pw_main_loop_get_loop(data.main_loop));
    pw_core_disconnect(data.core);
    pw_context_destroy(data.context);
    pw_main_loop_destroy(data.main_loop);
    pw_deinit();
    return passed ? 0 : 1;
}

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], "--metadata-layouts") == 0) {
        putchar('[');
        for (uint32_t type = SPA_META_AcquisitionIdentity; type <= SPA_META_ElectricalTrigger; type++)
            printf("%s{\"type\":%u,\"size\":%u,\"required\":false}",
                type == SPA_META_AcquisitionIdentity ? "" : ",", type, spa_meta_record_size(type));
        puts("]");
        return 0;
    }
    if (argc == 3 && strcmp(argv[2], "--cold-required") == 0)
        return fixture_cold_producers(argv[1]);
    return fixture_peer_main(argc, argv);
}
