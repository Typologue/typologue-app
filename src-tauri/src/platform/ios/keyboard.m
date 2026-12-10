#import <GameController/GCKeyboard.h>

int typologue_ios_has_study_hardware_keyboard(void) {
    return [GCKeyboard coalescedKeyboard] != nil;
}
