// Hola: a greeting, then a banner at the top right for 300 frames, from a script.
#include <akamkd_mod.hpp>

static void hola() {
    akamkd::log("Hola started on the script thread");
    akamkd::notify("Hello from a native AKAMKD mod");
    for (int frame = 0; frame < 300; ++frame) {
        akamkd::rect(.725f, .035f, .25f, .052f, 0x19122CEB);
        akamkd::rect(.725f, .035f, .002f, .052f, 0xFF5CB1FF);
        akamkd::text("AKAMKD   /   Example mod", .85f, .047f, .02f, 0xFFFAFFFF, 1);
        if (!akamkd::wait(0))
            return;
    }
}

AKAMKD_SCRIPT(hola)
