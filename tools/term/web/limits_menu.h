// Inline sliders for Blood's ordered tab budget choices. Keep the source
// indices so the result still passes through the ordinary context menu API.
@interface HsmBudgetSlider : NSSlider
@property(nonatomic, weak) HsmDrop *owner;
@property(nonatomic, weak) NSMenu *context;
@property(nonatomic, weak) NSTextField *readout;
@property(nonatomic, strong) NSMutableArray<NSString *> *values;
@property(nonatomic) NSInteger firstChoice;
@property(nonatomic) BOOL draggingBudget;
@end

@implementation HsmBudgetSlider
- (void)changed:(id)sender {
    (void)sender;
    NSInteger position = self.integerValue;
    if (position < 0 || position >= (NSInteger)self.values.count) return;
    self.readout.stringValue = self.values[position];
    self.accessibilityValueDescription = self.readout.stringValue;
    if (!self.draggingBudget) {
        self.owner.choice = self.firstChoice + position;
        [self.context cancelTracking];
    }
}

- (void)mouseDown:(NSEvent *)event {
    self.draggingBudget = YES;
    [super mouseDown:event];
    self.draggingBudget = NO;
    [self changed:self];
}
@end

static BOOL hsm_limit_menu_item(NSMenu *menu, NSString *raw, NSInteger index, HsmDrop *owner) {
    BOOL ram = [raw hasPrefix:@"RAM\t"];
    if (!ram && ![raw hasPrefix:@"vCPU\t"]) return NO;
    NSString *kind = ram ? @"RAM" : @"vCPU";
    NSString *value = [raw substringFromIndex:kind.length + 1];
    BOOL checked = [value hasPrefix:@"✓  "];
    if (checked) value = [value substringFromIndex:3];
    NSMenuItem *item = menu.itemArray.lastObject;
    HsmBudgetSlider *slider;
    if ([item.title isEqual:kind] && [item.representedObject isKindOfClass:HsmBudgetSlider.class]) {
        slider = item.representedObject;
    } else {
        if (!ram) [menu addItemWithTitle:@"Tab budgets · Live limits optional" action:nil keyEquivalent:@""];
        item = [menu addItemWithTitle:kind action:nil keyEquivalent:@""];
        NSView *row = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 258, 24)];
        NSTextField *title = [NSTextField labelWithString:kind];
        title.frame = NSMakeRect(18, 3, 68, 18);
        [row addSubview:title];
        NSTextField *readout = [NSTextField labelWithString:@"Off"];
        readout.font = [NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightRegular];
        readout.alignment = NSTextAlignmentRight;
        readout.frame = NSMakeRect(193, 4, 54, 16);
        [row addSubview:readout];
        slider = [[HsmBudgetSlider alloc] initWithFrame:NSMakeRect(82, 2, 112, 20)];
        slider.values = [NSMutableArray array];
        slider.firstChoice = index;
        slider.owner = owner;
        slider.context = menu;
        slider.readout = readout;
        slider.target = slider;
        slider.action = @selector(changed:);
        slider.continuous = YES;
        slider.controlSize = NSControlSizeSmall;
        slider.minValue = 0;
        slider.accessibilityLabel = kind;
        slider.toolTip = ram ? @"New shells use Go and Node.js defaults. Live mode ends the largest program over the tab budget."
                             : @"New shells get tool defaults. Live mode briefly pauses programs across this tab.";
        slider.accessibilityHelp = slider.toolTip;
        [row addSubview:slider];
        // Keep this custom view enabled under NSMenu automatic validation.
        item.target = slider;
        item.action = @selector(changed:);
        item.representedObject = slider;
        item.view = row;
    }
    [slider.values addObject:value];
    NSInteger count = (NSInteger)slider.values.count;
    slider.maxValue = MAX(1, count - 1);
    slider.numberOfTickMarks = MAX(2, count);
    slider.allowsTickMarkValuesOnly = YES;
    if (checked) {
        slider.integerValue = count - 1;
        slider.readout.stringValue = value;
        slider.accessibilityValueDescription = value;
    }
    return YES;
}
