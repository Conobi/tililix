from tililix_bench.perf_sched import availability, sch_delays_ms

TIMEHIST = """\
           time    cpu  task name                       wait time  sch delay   run time
                        [tid/pid]                          (msec)     (msec)     (msec)
--------------- ------  ------------------------------  ---------  ---------  ---------
   79371.874569 [0011]  tililix[4242]                       0.014      0.120      1.148
   79371.874600 [0002]  gmain[4243/4242]                    0.000      0.500      0.010
   79371.875000 [0011]  tililix[4242]                       2.000      3.250      0.400
"""


def test_sch_delays_of_one_thread():
    assert sch_delays_ms(TIMEHIST, 4242) == [0.12, 3.25]
    assert sch_delays_ms(TIMEHIST, 4243) == [0.5]


def test_availability_explains_what_is_missing():
    assert availability(None, 2, 1000).startswith("perf not found")
    assert "kernel.perf_event_paranoid=2" in availability("/usr/bin/perf", 2, 1000)
    assert availability("/usr/bin/perf", -1, 1000) is None
    assert availability("/usr/bin/perf", 2, 0) is None
