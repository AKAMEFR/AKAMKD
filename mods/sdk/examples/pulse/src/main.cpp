// Pulse: a greeting when the title starts, then a log line every 30 seconds.
#include <akamkd_mod.hpp>

static uint32_t pulse() {
    static bool first = true;
    if (first) {
        akamkd::notify("Pulse  /  Running on the script thread");
        first = false;
    }
    akamkd::log("[Pulse] tick");
    return 30000;
}

AKAMKD_TICK(pulse)
