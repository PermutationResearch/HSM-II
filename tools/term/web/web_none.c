/* Where there is no WebKit, as on the Linux machines that run the tests, the
 * terminal has no browser and takes no dropped files. */
#include <stdint.h>

void hsm_web_place(uint64_t host, uint64_t wake, double x, double y, double w, double h, uint32_t shown, uint32_t dark) {
    (void)host; (void)wake; (void)x; (void)y; (void)w; (void)h; (void)shown; (void)dark;
}
uint32_t hsm_web_left(uint64_t host) { (void)host; return 0; }
uint32_t hsm_drop_watch(uint64_t host, uint64_t wake) { (void)host; (void)wake; return 0; }
uint64_t hsm_drop_take(uint64_t host, char *into, uint64_t room) { (void)host; (void)into; (void)room; return 0; }
