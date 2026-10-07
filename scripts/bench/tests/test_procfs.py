import pytest

from tililix_bench.procfs import (
    SchedStat,
    descendants,
    pane_of,
    parse_pss_kib,
    parse_schedstat,
    parse_stat,
    parse_status_kib,
    parse_vm_hwm_kib,
    run_queue,
    thread_samples,
)


def test_run_queue_delay_between_two_samples():
    before = parse_schedstat("4786456 279928 16\n")
    after = parse_schedstat("9786456 2279928 116\n")
    rq = run_queue(before, after)
    assert rq.wait_ms == 2.0
    assert rq.slices == 100
    assert rq.mean_us == 20.0


def test_run_queue_without_slices_has_no_mean():
    sample = parse_schedstat("1 2 3\n")
    assert run_queue(sample, sample).mean_us == 0.0


def test_nice_survives_odd_command_names():
    text = "1234 (a) b) S 1 1234 1234 0 -1 4194560 100 0 0 0 5 3 0 0 20 -5 1 0 100 1000 200\n"
    assert parse_stat(text) == ("a) b", -5)


def test_peak_rss():
    status = "Name:\ttililix\nVmHWM:\t  204800 kB\nVmRSS:\t   1024 kB\n"
    assert parse_vm_hwm_kib(status) == 204800


def test_the_pane_of_a_process_from_its_environment():
    assert pane_of(b"PATH=/usr/bin\0TILILIX_PANE=3\0") == 3
    assert pane_of(b"PATH=/usr/bin\0") is None


def test_descendants_walk_the_whole_tree():
    tree = {1: [2, 3], 2: [4], 3: [], 4: []}
    assert descendants(1, lambda pid: tree.get(pid, [])) == [2, 3, 4]


def test_pss_from_smaps_rollup():
    text = "00400000-7ffd0000 ---p 00000000 00:00 0 [rollup]\nRss:  20480 kB\nPss:  10240 kB\nPss_Anon:  8000 kB\n"
    assert parse_pss_kib(text) == 10240


def test_any_kib_field_of_status():
    status = "VmHWM:\t    2048 kB\nVmRSS:\t    1024 kB\n"
    assert parse_status_kib(status, "VmRSS") == 1024
    with pytest.raises(ValueError, match="no VmSwap line"):
        parse_status_kib(status, "VmSwap")


def test_thread_samples_read_every_thread_and_skip_vanished_ones(tmp_path):
    task = tmp_path / "42" / "task"
    for tid, comm, stat in ((42, "tililix", "10 2 3"), (43, "tililix-parse-1", "4 5 6")):
        d = task / str(tid)
        d.mkdir(parents=True)
        (d / "comm").write_text(comm + "\n")
        (d / "schedstat").write_text(stat + "\n")
    (task / "44").mkdir()
    assert thread_samples(42, proc=tmp_path) == {
        42: ("tililix", SchedStat(10, 2, 3)),
        43: ("tililix-parse-1", SchedStat(4, 5, 6)),
    }
