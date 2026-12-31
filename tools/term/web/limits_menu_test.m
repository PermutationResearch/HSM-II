// Run on macOS with node --test pane_menu.test.mjs
// No session or pasteboard. Use the same NSMenu builder as the tab context menu.
#include "drop.m"
#include <assert.h>
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    abort();
}
int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        HsmDrop *owner = [HsmDrop new];
        NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Fixture"];
        NSInteger index = 3;
        for (NSString *raw in @[@"vCPU\tOff", @"vCPU\t1", @"vCPU\t✓  2", @"vCPU\t4",
                                @"RAM\t✓  Off", @"RAM\t1 GiB", @"RAM\t2 GiB"]) {
            assert(hsm_limit_menu_item(menu, raw, index++, owner));
        }
        assert(!hsm_limit_menu_item(menu, @"Move\tNew tab", index, owner));
        assert(menu.numberOfItems == 3);
        [menu update];
        HsmBudgetSlider *cpu = [menu itemAtIndex:1].representedObject;
        HsmBudgetSlider *ram = [menu itemAtIndex:2].representedObject;
        assert(cpu.enabled && ram.enabled && cpu.integerValue == 2 && ram.integerValue == 0);
        assert([cpu.accessibilityLabel isEqual:@"vCPU"] && [ram.accessibilityLabel isEqual:@"RAM"]);
        assert([cpu.readout.stringValue isEqual:@"2"] && [ram.readout.stringValue isEqual:@"Off"]);
        assert(cpu.frame.size.width == 112 && cpu.frame.size.height == 20);
        assert(owner.choice == 0);
        cpu.draggingBudget = YES;
        cpu.integerValue = 3;
        [cpu sendAction:cpu.action to:cpu.target];
        assert(owner.choice == 0 && [cpu.readout.stringValue isEqual:@"4"]);
        cpu.draggingBudget = NO;
        [cpu sendAction:cpu.action to:cpu.target];
        assert(owner.choice == 6);
        ram.integerValue = 1;
        [ram sendAction:ram.action to:ram.target];
        assert(owner.choice == 8 && [ram.accessibilityValueDescription isEqual:@"1 GiB"]);
        puts("Passed AppKit slider checks for size, labels, selected ticks, drag preview, release and choice indices.");
    }
}
