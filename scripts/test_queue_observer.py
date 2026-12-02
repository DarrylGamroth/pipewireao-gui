#!/usr/bin/env python3
"""Bounded private-core GUI check using maintained independent-record queue peers."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import shlex
import subprocess
import tempfile
import time
import uuid


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def stop(process):
    if process is not None and process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=3)


def verify_report(report, peer_text, name):
    source = {}
    for line in peer_text.splitlines():
        if line.startswith("GUI_METADATA "):
            _, publication, type_id, payload = line.split()
            source.setdefault(int(publication), {})[int(type_id)] = bytes.fromhex(payload)
    if not report["observer_detached"] or any(feed["samples"] < 8 for feed in report["feeds"]):
        raise RuntimeError("missing owned samples/observer detach receipt")
    checked = record_count = selector_count = 0
    unavailable_seen = False
    for feed in report["feeds"]:
        receipts = feed["sample_metadata_receipts"]
        if len(receipts) != feed["samples"]:
            raise RuntimeError("missing bounded metadata receipts")
        observed = []
        for receipt in receipts:
            observed.append(receipt)
            publication = receipt["publication_sequence"]
            copied = {record["type_id"]: bytes(record["bytes"]) for record in receipt["records"]}
            if len(copied) != len(receipt["records"]) or copied != source[publication]:
                raise RuntimeError("owned fact records differ from immutable source records")
            record_count += len(copied)
            identity = receipt["acquisition"]
            native_sequence = (publication - 1) // 2 + 1 if name == "republication" else publication
            if name == "opaque":
                if identity is not None or len(copied) != 2:
                    raise RuntimeError("opaque-only source invented acquisition facts")
                optical = trigger = None
            else:
                expected_sequence = native_sequence + ((1 << 64) - 1 - 64 if name in ("fullwidth", "republication") else 0)
                if identity != {"domain": [160] + [0] * 15, "generation": (1 << 64) - 1, "sequence": expected_sequence}:
                    raise RuntimeError("full acquisition identity changed")
                optical = (native_sequence - 1) % 4 if name in ("classifications", "republication") else native_sequence % 4
                trigger = (native_sequence - 1) // 4 % 4 if name in ("classifications", "republication") else 2 if native_sequence % 2 else 1
                optical = ("Absent", "Unfringed", "Fringed", "Mixed")[optical]
                trigger = ("Absent", "Low", "High", "Mixed")[trigger]
                if name == "recycle-invalid" and publication >= 32:
                    optical = trigger = None
                    unavailable_seen = True
                timing = next(record for record in receipt["records"] if record["name"] == "Exposure timing")
                fields = dict(timing["fields"])
                if fields["Exposure start (ns)"] != str(native_sequence * 2000000) or fields["Duration (ns)"] != "2000000" or fields["Clock"] != "MODEL":
                    raise RuntimeError("exposure interval/clock changed")
                absolute = dict(next(record for record in receipt["records"] if record["name"] == "Absolute time")["fields"])
                if absolute["Timestamp 1"] != f"{(1 << 63) - 4} s + {native_sequence} ns":
                    raise RuntimeError("absolute timestamp lost integer precision")
            if receipt["optical_classification"] != optical or receipt["trigger_classification"] != trigger:
                raise RuntimeError("independent classification projections changed")
            for selection in receipt["optical_selections"]:
                matching = [previous for previous in observed
                            if previous["optical_classification"] == selection["optical"]
                            and (selection["trigger"] is None or previous["trigger_classification"] == selection["trigger"])]
                expected = matching[-1]["publication_sequence"] if matching else None
                if selection["selected_publication"] != expected:
                    raise RuntimeError("production optical/chop selector admitted a contradictory frame or lost a matching frame")
                selector_count += 1
            checked += 1
        if name == "classifications" and len({(item["optical_classification"], item["trigger_classification"]) for item in receipts}) != 16:
            raise RuntimeError("independent classification matrix incompletely observed")
        if name == "republication":
            identities = [item["acquisition"]["sequence"] for item in receipts]
            if len(set(identities)) == len(identities):
                raise RuntimeError("no retained acquisition republication observed")
    if name == "recycle-invalid" and not unavailable_seen:
        raise RuntimeError("reused invalid optical/electrical records were not observed")
    return {"owned_samples_checked": checked, "exact_fact_records_checked": record_count,
            "production_optical_selector_assertions": selector_count}


def run_case(args, client, name="records"):
    invalid = name in ("invalid-identity", "invalid-classification", "invalid-absolute")
    preflight = name in ("missing-required", "malformed-layout")
    cold = name == "cold-required"
    case = args.output / name
    case.mkdir()
    remote = "gui-records-" + uuid.uuid4().hex
    result = {"case": name, "invalid_payload": invalid, "preparation_rejection": preflight, "remote": remote}
    daemon = peer = gui = None
    with tempfile.TemporaryDirectory(prefix="gui-records-") as runtime_name:
        runtime = Path(runtime_name)
        env = os.environ.copy()
        env.update(PIPEWIREAO_RUNTIME_DIR=str(runtime), XDG_RUNTIME_DIR=str(runtime), GUI_QUEUE_CASE=name,
                   PIPEWIREAO_MODULE_DIR=str(args.sdk / "lib/pipewire-ao-0.3"),
                   PIPEWIREAO_CONFIG_DIR=str(args.sdk / "share/pipewire-ao"),
                   PIPEWIREAO_SPA_PLUGIN_DIR=str(args.sdk / "lib/spa-ao-0.2"), LD_LIBRARY_PATH=str(args.sdk / "lib"))
        opaque = name in ("opaque", "missing-required")
        metadata = [{"type": 0x3fe, "size": 8, "required": True}] if opaque else args.metadata_layouts
        configuration = {
            "context.properties": {"core.daemon": True, "core.name": remote, "library.use-fallback": False,
                "support.dbus": False, "context.data-loops": [
                    {"loop.name": "queue-capture", "loop.class": "data.rt", "loop.idle": "eventfd"},
                    {"loop.name": "queue-playback", "loop.class": "data.rt", "loop.idle": "eventfd"}]},
            "context.spa-libs": {"support.*": "support/libspa-support"},
            "context.modules": [{"name": "libpipewire-module-" + module} for module in
                ("scheduler-v1", "protocol-native", "client-node", "access")] + [
                {"name": "libpipewire-module-link-factory", "args": {"allow.link.passive": True}},
                {"name": "libpipewire-module-queue", "args": {
                    "metadata": metadata, "queue.max-buffers": 1, "queue.overflow": "drop-oldest",
                    "queue.storage": "copy", "queue.media": "application/ndarray",
                    "capture.props": {"node.name": "test.remote-queue-input", "node.loop.name": "queue-capture"},
                    "playback.props": {"node.name": "test.remote-queue-output", "node.loop.name": "queue-playback", "media.name": "test-queue"}}}]}
        if cold:
            configuration["context.modules"] = [module for module in configuration["context.modules"]
                                                if module["name"] != "libpipewire-module-queue"]
        config = case / "private.conf"
        config.write_text("# Generated private test fixture.\n" + json.dumps(configuration, indent=2) + "\n")
        result["configuration_sha256"] = digest(config)
        try:
            with (case / "daemon.log").open("w") as daemon_log, (case / "peer.log").open("w") as peer_log, (case / "gui.log").open("w") as gui_log:
                daemon = subprocess.Popen([str(args.sdk / "bin/pipewire-ao"), "-c", str(config)], env=env, stdout=daemon_log, stderr=subprocess.STDOUT)
                deadline = time.monotonic() + 5
                while not (runtime / remote).is_socket():
                    if daemon.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("owned private daemon not ready")
                    time.sleep(.01)
                peer_option = "--cold-required" if cold else "--opaque-missing" if name == "missing-required" else "--opaque" if opaque else "--metadata-records"
                peer_command = [str(client), remote, peer_option]
                peer = subprocess.Popen(peer_command, env=env, stdout=peer_log, stderr=subprocess.STDOUT)
                result["peer_command"] = peer_command
                if cold:
                    deadline = time.monotonic() + 5
                    while "COLD_READY producer_count=2 native_consumers=0 buffers=0/0" not in (case / "peer.log").read_text():
                        if peer.poll() is not None or time.monotonic() >= deadline:
                            raise RuntimeError("cold sources did not advertise before allocating any pool")
                        time.sleep(.01)
                    result["zero_native_consumers_and_pools_before_gui"] = True
                if preflight:
                    result["peer_exit"] = peer.wait(timeout=10)
                    if result["peer_exit"] == 0 or "GUI_METADATA " in (case / "peer.log").read_text():
                        raise RuntimeError("missing/wrong required layout reached publication")
                    diagnostic = (case / "peer.log").read_text() + (case / "daemon.log").read_text()
                    if "alloc buffers: Operation not supported" not in diagnostic:
                        raise RuntimeError("missing native allocation rejection diagnostic")
                    result["admission_diagnostic"] = "error alloc buffers: Operation not supported"
                    result["rejected_before_publication"] = True
                else:
                    count = "64" if invalid else "40" if name in ("classifications", "republication", "recycle-invalid") else "8"
                    command = [str(args.gui_observer), "--samples", count, remote,
                               "test.remote-queue-producer", "test-producer",
                               "test.cold-required-producer-2" if cold else "test.remote-queue-output",
                               "test-producer-2" if cold else "test-queue"]
                    result["gui_command"] = command
                    gui = subprocess.Popen(command, env=env, stdout=gui_log, stderr=subprocess.STDOUT)
                    result["gui_exit"] = gui.wait(timeout=35)
                    text = (case / "gui.log").read_text()
                    if invalid:
                        if result["gui_exit"] == 0 or "invalid independent sample metadata" not in text:
                            raise RuntimeError("malformed independent record did not retire GUI observation")
                        result["invalidated_with_diagnostic"] = True
                        result["healthy_peer_claim"] = False
                    else:
                        if result["gui_exit"] != 0:
                            raise RuntimeError("production GUI observer failed")
                        report = [json.loads(line) for line in text.splitlines() if line.startswith("{")][-1]
                        result.update(verify_report(report, (case / "peer.log").read_text(), name))
                        result["gui_report"] = report
                        if cold:
                            required = {layout["type"]: layout["size"] for layout in args.metadata_layouts}
                            for feed in report["feeds"]:
                                for receipt in feed["sample_metadata_receipts"]:
                                    observed = {record["type_id"]: record for record in receipt["records"]}
                                    if not all(type_id in observed and len(observed[type_id]["bytes"]) == size
                                               and observed[type_id]["validity"] is True
                                               for type_id, size in required.items()):
                                        raise RuntimeError("GUI cold connection omitted a required source record")
                            result["cold_required_layouts_received"] = required
                        result["peer_exit"] = peer.wait(timeout=18)
                        if result["peer_exit"] != 0:
                            raise RuntimeError("maintained native peers lost exact payload/metadata frames")
                        if cold:
                            if "native_consumers=0 result=pass" not in (case / "peer.log").read_text():
                                raise RuntimeError("cold standalone sources did not complete")
                            result["gui_was_sole_consumer"] = True
                        else:
                            ordinals = re.findall(r"receipt sequence=\d+ .*buffer-ordinal=(\d+)", (case / "peer.log").read_text())
                            if len(ordinals) != 64 or len(set(ordinals)) >= 64:
                                raise RuntimeError("missing recycled-buffer evidence")
                            result.update(native_peer_frames=64, native_recycled_buffer_count=len(set(ordinals)))
                result["passed"] = True
        except Exception as error:
            result.update(passed=False, error=str(error))
        finally:
            for process in (gui, peer, daemon):
                stop(process)
            result["owned_processes_exited"] = all(p is None or p.poll() is not None for p in (gui, peer, daemon))
    result["runtime_directory_removed"] = not runtime.exists()
    result["private_socket_removed_after_cleanup"] = not (runtime / remote).exists()
    (case / "receipt.json").write_text(json.dumps(result, indent=2) + "\n")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, required=True)
    parser.add_argument("--queue-sha256", required=True)
    parser.add_argument("--queue-test-source", type=Path, required=True)
    parser.add_argument("--gui-observer", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--invalid", action="store_true")
    parser.add_argument("--matrix", action="store_true")
    parser.add_argument("--cold-only", action="store_true", help="require the GUI to cold-negotiate metadata as sole consumer of two standalone producers")
    args = parser.parse_args()
    for name in ("sdk", "queue_test_source", "gui_observer", "output"):
        setattr(args, name, getattr(args, name).resolve())
    args.output.mkdir(parents=True, exist_ok=False)
    module = args.sdk / "lib/pipewire-ao-0.3/libpipewire-module-queue.so"
    if digest(module) != args.queue_sha256:
        raise RuntimeError("SDK queue module differs from supplied binary hash")
    wrapper = Path(__file__).with_name("queue_observer_fixture.c").resolve()
    env = os.environ.copy()
    env.update(PKG_CONFIG_PATH=str(args.sdk / "lib/pkgconfig"), LD_LIBRARY_PATH=str(args.sdk / "lib"))
    flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "libpipewire-ao-0.3"], env=env, text=True))
    maintained = args.queue_test_source.read_text()
    substitutions = {
        "sequence * 256u + i": "fixture_payload_sequence(sequence) * 256u + i",
        "*sequence * 256u + i": "fixture_payload_sequence(*sequence) * 256u + i",
        "identity->sequence != *sequence": "identity->sequence != fixture_acquisition_sequence(*sequence)",
        "timing->start_nsec != header->pts": "timing->start_nsec != fixture_exposure_start(header->pts)",
        "absolute->events[0].nanoseconds != *sequence": "absolute->events[0].nanoseconds != fixture_payload_sequence(*sequence)",
        "absolute->events[0].clock != (*sequence % 2 ? SPA_META_CLOCK_REALTIME : SPA_META_CLOCK_TAI)": "absolute->events[0].clock != (fixture_payload_sequence(*sequence) % 2 ? SPA_META_CLOCK_REALTIME : SPA_META_CLOCK_TAI)",
        "optical->classification != *sequence % 4": "optical->classification != fixture_optical(*sequence)",
        "trigger->classification != (*sequence % 2 ? SPA_META_TRIGGER_HIGH : SPA_META_TRIGGER_LOW)": "trigger->classification != fixture_trigger(*sequence)",
        "spa_meta_record_size(type)": "fixture_record_size(type, endpoint == &endpoint->test->producer)",
        "\tif (observer->test->metadata_records) {": "\tif (fixture_case(\"recycle-invalid\") && *sequence >= 32) {\n\t\tconst struct spa_meta *o = spa_buffer_find_meta(buffer, SPA_META_OpticalChopping);\n\t\tconst struct spa_meta *t = spa_buffer_find_meta(buffer, SPA_META_ElectricalTrigger);\n\t\treturn o && t && spa_meta_bytes_zero(o->data, o->size) && spa_meta_bytes_zero(t->data, t->size);\n\t}\n\tif (observer->test->metadata_records) {",
    }
    for old in sorted(substitutions, key=len, reverse=True):
        if maintained.count(old) != 1:
            raise RuntimeError("maintained queue fixture expectation changed: " + old)
        maintained = maintained.replace(old, substitutions[old])
    adapted = args.output / "queue-peer-expectations.c"
    adapted.write_text(maintained)
    client = args.output / "queue-observer-peer"
    command = ["cc", "-std=gnu11", "-O2", "-pthread", f'-DQUEUE_TEST_SOURCE="{adapted}"',
               "-I" + str(args.queue_test_source.parent), str(wrapper), "-o", str(client)] + flags
    subprocess.run(command, env=env, check=True, timeout=30)
    args.metadata_layouts = json.loads(subprocess.check_output([str(client), "--metadata-layouts"], env=env, text=True))
    receipt = {"diagnostic": True, "metadata_contract": "independent SPA records", "driver_sha256": digest(__file__),
               "compile_command": command, "sdk": str(args.sdk), "queue_module_sha256": digest(module),
               "maintained_peer_source": str(args.queue_test_source), "maintained_peer_source_sha256": digest(args.queue_test_source),
               "fixture_expectation_substitutions": substitutions, "adapted_peer_sha256": digest(adapted),
               "wrapper_sha256": digest(wrapper), "gui_observer_sha256": digest(args.gui_observer),
               "daemon_sha256": digest(args.sdk / "bin/pipewire-ao"), "metadata_layouts": args.metadata_layouts, "cases": []}
    cases = ["records", "invalid-classification"] if args.invalid else ["records"]
    if args.matrix:
        cases = ["records", "opaque", "fullwidth", "classifications", "republication", "recycle-invalid",
                 "missing-required", "malformed-layout", "invalid-identity", "invalid-classification", "invalid-absolute", "cold-required"]
    if args.cold_only:
        cases = ["cold-required"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    for name in cases:
        receipt["cases"].append(run_case(args, client, name))
    receipt["passed"] = all(case["passed"] for case in receipt["cases"])
    (args.output / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
    print(json.dumps({"passed": receipt["passed"], "receipt": str(args.output / "receipt.json")}))
    return 0 if receipt["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
