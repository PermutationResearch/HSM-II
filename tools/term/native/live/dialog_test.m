// Offscreen AppKit controls. Compile as a separate test executable.
#define main blood_dialog_main
#import "dialog.m"
#undef main
#import <assert.h>

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        NSButton *button = [[NSButton alloc] initWithFrame:NSZeroRect];
        NSMutableArray *items = [NSMutableArray arrayWithObjects:
            @{@"label":@"One",@"group":@"Letters"},
            @{@"label":@"Two",@"group":@"Numbers",@"current":@YES,@"detail":@"Second"},
            @{@"label":@"Three",@"group":@"Numbers"},nil];
        for (int i=0; i<220; ++i) [items addObject:@{@"label":@"Duplicate"}];
        [items addObject:@{@"label":@"Last"}];
        BloodPicker *p = [[BloodPicker alloc] initWithOptions:@{@"items":items} confirm:button];
        assert(p.rows.count == 202 && p.answer.integerValue == 1);
        assert([p control:p.search textView:[[NSTextView alloc] initWithFrame:NSZeroRect] doCommandBySelector:@selector(moveDown:)]);
        assert(p.answer.integerValue == 2);
        NSTextField *row = (NSTextField *)[p tableView:p.table viewForTableColumn:nil row:3];
        assert([row.stringValue containsString:@"✓"] && [row.stringValue containsString:@"Second"]);
        [p step:-1];
        assert(p.answer.integerValue == 1);
        p.search.stringValue = @"LaSt";
        [p filter];
        assert(p.answer.integerValue == items.count && button.enabled);
        p.search.stringValue = @"duplicate";
        [p filter];
        assert(p.rows.count == 200 && p.answer.integerValue == 4);
        p.search.stringValue = @"absent";
        [p filter];
        assert(!button.enabled && p.answer == nil);
        puts("PASS AppKit picker filtering, cap, grouping, keyboard, current row and no match");
    }
    return 0;
}
