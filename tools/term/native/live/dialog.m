#import <AppKit/AppKit.h>

@interface BloodPicker : NSObject<NSTableViewDataSource,NSTableViewDelegate,NSSearchFieldDelegate>
@property(nonatomic,strong) NSSearchField *search;
@property(nonatomic,strong) NSTableView *table;
@property(nonatomic,strong) NSArray *items;
@property(nonatomic,strong) NSMutableArray *rows;
@property(nonatomic,weak) NSButton *confirm;
@property(nonatomic,strong) NSView *view;
@end

@implementation BloodPicker
- (instancetype)initWithOptions:(NSDictionary *)opts confirm:(NSButton *)confirm {
    if (!(self = [super init])) return nil;
    _items = opts[@"items"];
    _confirm = confirm;
    _view = [[NSView alloc] initWithFrame:NSMakeRect(0,0,400,262)];
    _search = [[NSSearchField alloc] initWithFrame:NSMakeRect(0,234,400,26)];
    _search.placeholderString = opts[@"placeholder"] ?: @"Filter choices";
    _search.accessibilityLabel = _search.placeholderString;
    _search.delegate = self;
    [_view addSubview:_search];
    NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0,0,400,226)];
    scroll.hasVerticalScroller = YES;
    _table = [[NSTableView alloc] initWithFrame:scroll.bounds];
    _table.headerView = nil;
    _table.delegate = self;
    _table.dataSource = self;
    _table.target = self;
    _table.doubleAction = @selector(choose:);
    _table.rowHeight = 26;
    _table.accessibilityLabel = _search.placeholderString;
    NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:@"choice"];
    column.width = 378;
    [_table addTableColumn:column];
    scroll.documentView = _table;
    [_view addSubview:scroll];
    [self filter];
    return self;
}
- (void)filter {
    self.rows = [NSMutableArray array];
    NSString *last = nil;
    NSInteger count = 0;
    for (NSUInteger i=0; i<self.items.count && count<200; ++i) {
        NSDictionary *item = self.items[i];
        if (self.search.stringValue.length &&
            ![item[@"label"] localizedCaseInsensitiveContainsString:self.search.stringValue]) continue;
        NSString *group = item[@"group"];
        if (group.length && ![group isEqual:last]) [self.rows addObject:group];
        last = group;
        [self.rows addObject:@(i)];
        ++count;
    }
    [self.table reloadData];
    [self.table deselectAll:nil];
    [self step:1];
    self.confirm.enabled = count > 0;
}
- (void)step:(NSInteger)delta {
    NSInteger index = self.table.selectedRow;
    while ((index += delta) >= 0 && index < (NSInteger)self.rows.count) {
        if (![self.rows[index] isKindOfClass:NSNumber.class]) continue;
        [self.table selectRowIndexes:[NSIndexSet indexSetWithIndex:index] byExtendingSelection:NO];
        [self.table scrollRowToVisible:index];
        return;
    }
}
- (NSNumber *)answer {
    NSInteger i = self.table.selectedRow;
    if (i < 0 || i >= (NSInteger)self.rows.count || ![self.rows[i] isKindOfClass:NSNumber.class]) return nil;
    return @([self.rows[i] integerValue]+1);
}
- (void)choose:(id)sender {
    if ([self answer] && self.table.clickedRow == self.table.selectedRow) [self.confirm performClick:nil];
}
- (NSInteger)numberOfRowsInTableView:(NSTableView *)table { return self.rows.count; }
- (BOOL)tableView:(NSTableView *)table shouldSelectRow:(NSInteger)row {
    return [self.rows[row] isKindOfClass:NSNumber.class];
}
- (BOOL)tableView:(NSTableView *)table isGroupRow:(NSInteger)row {
    return [self.rows[row] isKindOfClass:NSString.class];
}
- (NSView *)tableView:(NSTableView *)table viewForTableColumn:(NSTableColumn *)column row:(NSInteger)row {
    id entry = self.rows[row];
    if ([entry isKindOfClass:NSString.class]) return [NSTextField labelWithString:entry];
    NSDictionary *item = self.items[[entry unsignedIntegerValue]];
    NSString *label = item[@"label"];
    NSString *detail = item[@"detail"];
    NSString *prefix = [item[@"current"] boolValue] ? @"✓  " : @"    ";
    NSMutableAttributedString *title = [[NSMutableAttributedString alloc] initWithString:[prefix stringByAppendingString:label]];
    if (detail.length) [title appendAttributedString:[[NSAttributedString alloc]
        initWithString:[@"    " stringByAppendingString:detail] attributes:@{NSForegroundColorAttributeName:NSColor.secondaryLabelColor}]];
    NSTextField *cell = [NSTextField labelWithAttributedString:title];
    cell.lineBreakMode = NSLineBreakByTruncatingTail;
    cell.toolTip = detail;
    return cell;
}
- (void)controlTextDidChange:(NSNotification *)notification { [self filter]; }
- (BOOL)control:(NSControl *)control textView:(NSTextView *)textView doCommandBySelector:(SEL)command {
    if (command == @selector(moveDown:)) [self step:1];
    else if (command == @selector(moveUp:)) [self step:-1];
    else if (command == @selector(insertNewline:)) [self.confirm performClick:nil];
    else if (command == @selector(cancelOperation:)) [NSApp abortModal];
    else return NO;
    return YES;
}
@end

// JSON on stdin avoids interpreting prompt text or notification bodies as source.
int main(void) {
    @autoreleasepool {
        NSData *data = [[NSFileHandle fileHandleWithStandardInput] readDataToEndOfFile];
        NSDictionary *args = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
        if (![args isKindOfClass:NSDictionary.class]) return 2;
        NSString *method = args[@"method"];
        NSDictionary *opts = args[@"opts"];
        id result = NSNull.null;
        [NSApplication sharedApplication];
        if ([method isEqual:@"notify"] || [method isEqual:@"remove"]) {
            NSString *key = [NSString stringWithFormat:@"blood.%@.%@",args[@"owner"],opts[@"id"] ?: @""];
            NSString *front = NSWorkspace.sharedWorkspace.frontmostApplication.executableURL.path.stringByDeletingLastPathComponent;
            NSString *bin = NSProcessInfo.processInfo.arguments.firstObject.stringByDeletingLastPathComponent;
            if ([method isEqual:@"notify"] && [front.stringByResolvingSymlinksInPath isEqual:bin.stringByResolvingSymlinksInPath]) {
                [[NSFileHandle fileHandleWithStandardOutput] writeData:[@"[false]" dataUsingEncoding:NSUTF8StringEncoding]];
                return 0;
            }
            NSUserNotificationCenter *center = NSUserNotificationCenter.defaultUserNotificationCenter;
            for (NSUserNotification *item in center.deliveredNotifications) {
                if ([item.identifier isEqual:key]) [center removeDeliveredNotification:item];
            }
            if ([method isEqual:@"notify"]) {
                NSUserNotification *item = [[NSUserNotification alloc] init];
                item.title = opts[@"title"];
                item.informativeText = opts[@"body"];
                item.identifier = key;
                if (!opts[@"sound"] || [opts[@"sound"] boolValue]) item.soundName = NSUserNotificationDefaultSoundName;
                [center deliverNotification:item];
            }
            result = @(center != nil);
        } else {
            [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
            NSAlert *box = [[NSAlert alloc] init];
            box.messageText = opts[@"placeholder"] ?: @"Blood Chat";
            box.informativeText = [NSString stringWithFormat:@"Requested by %@",args[@"owner"]];
            [box addButtonWithTitle:opts[@"action"] ?: @"OK"];
            [box addButtonWithTitle:@"Cancel"];
            NSRect frame = NSMakeRect(0,0,380,28);
            NSTextField *text = nil;
            __attribute__((objc_precise_lifetime)) BloodPicker *pick = nil;
            if ([method isEqual:@"pick"]) {
                pick = [[BloodPicker alloc] initWithOptions:opts confirm:box.buttons.firstObject];
                box.accessoryView = pick.view;
                box.window.initialFirstResponder = pick.search;
            } else if ([method isEqual:@"prompt"]) {
                text = [[NSTextField alloc] initWithFrame:frame];
                text.stringValue = opts[@"value"] ?: @"";
                text.placeholderString = opts[@"placeholder"];
                text.accessibilityLabel = opts[@"placeholder"] ?: @"Response";
                box.accessoryView = text;
                box.window.initialFirstResponder = text;
            } else return 2;
            box.buttons[1].keyEquivalent = @"\e";
            [box layout];
            if (text) {
                [box.window makeFirstResponder:text];
                [text selectText:nil];
            }
            [NSApp activateIgnoringOtherApps:YES];
            if ([box runModal] == NSAlertFirstButtonReturn)
                result = pick ? (id)(pick.answer ?: (id)NSNull.null) : text.stringValue;
        }
        NSData *out = [NSJSONSerialization dataWithJSONObject:@[result] options:0 error:NULL];
        [[NSFileHandle fileHandleWithStandardOutput] writeData:out];
        return 0;
    }
}
