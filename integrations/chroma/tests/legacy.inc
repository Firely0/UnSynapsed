// Core entry points and the animation facade share the same effect encoder.
void reactive_effects(Api& api, bool legacy) {
    OK(api.Init());
    USC_Guid id = desktop;
    if (legacy) {
        // An older host never receives the request, even with valid data.
        const USC_Reactive pulse{USC_DURATION_SHORT, 255};
        EXPECT(api.CreateKeyboardEffect(USC_KEYBOARD_REACTIVE, &pulse, &id), 50);
        EXPECT(api.CreateMouseEffect(USC_MOUSE_REACTIVE, nullptr, &id), 50);
        EXPECT(api.CreateKeypadEffect(USC_KEYPAD_REACTIVE, nullptr, &id), 50);
        EXPECT(api.CreateEffect(huntsman, USC_GENERIC_REACTIVE, nullptr, &id), 50);
        CHECK(id == desktop);
        OK(api.UnInit());
        return;
    }
    USC_Reactive pulse{USC_DURATION_SHORT, 255};
    OK(api.CreateKeyboardEffect(USC_KEYBOARD_REACTIVE, &pulse, nullptr));
    pulse = {USC_DURATION_MEDIUM, 0xff0000};
    OK(api.PluginCoreCreateKeypadEffect(USC_KEYPAD_REACTIVE, &pulse, nullptr));
    USC_MouseReactive mouse{USC_MOUSE_ALL_LEDS, USC_DURATION_LONG, 0x8001};
    OK(api.CreateMouseEffect(USC_MOUSE_REACTIVE, &mouse, nullptr));
    mouse.led = USC_MOUSE_WHEEL;
    OK(api.PluginCoreCreateMouseEffect(USC_MOUSE_REACTIVE, &mouse, nullptr));
    mouse.led = USC_MOUSE_RIGHT_7;
    OK(api.CreateMouseEffect(USC_MOUSE_REACTIVE, &mouse, &id));
    OK(api.SetEffect(id));
    OK(api.DeleteEffect(id));
    USC_GenericReactive model{sizeof(USC_GenericReactive), 0, USC_DURATION_SHORT, 0xfedcba};
    OK(api.CreateEffect(huntsman, USC_GENERIC_REACTIVE, &model, nullptr));

    id = desktop;
    pulse.duration = 0;
    EXPECT(api.CreateKeyboardEffect(USC_KEYBOARD_REACTIVE, &pulse, &id), 87);
    pulse.duration = 4;
    EXPECT(api.CreateKeypadEffect(USC_KEYPAD_REACTIVE, &pulse, &id), 87);
    EXPECT(api.CreateMouseEffect(USC_MOUSE_REACTIVE, nullptr, &id), 87);
    mouse.color = 0x01000000;
    EXPECT(api.CreateMouseEffect(USC_MOUSE_REACTIVE, &mouse, &id), 87);
    mouse.color = 0;
    mouse.led = 18;
    EXPECT(api.CreateMouseEffect(USC_MOUSE_REACTIVE, &mouse, &id), 50);
    EXPECT(api.CreateEffect(desktop, USC_GENERIC_REACTIVE, nullptr, &id), 50);
    model.param = 1;
    EXPECT(api.CreateEffect(huntsman, USC_GENERIC_REACTIVE, &model, &id), 50);
    model.param = 0;
    --model.size;
    EXPECT(api.CreateEffect(huntsman, USC_GENERIC_REACTIVE, &model, &id), 87);
    CHECK(id == desktop);
    OK(api.UnInit());
}

void legacy_effects(Api& api) {
    OK(api.Init());
    const uint32_t red = 255;
    const USC_Breathing pair{1, red, 0xff0000};
    const USC_Breathing random{2, 0xffffffff, 0xffffffff}; // ignored colors
    const uint32_t left = USC_LEFT_TO_RIGHT, right = USC_RIGHT_TO_LEFT;
    OK(api.CreateKeyboardEffect(USC_KEYBOARD_BREATHING, &pair, nullptr));
    OK(api.CreateKeyboardEffect(USC_KEYBOARD_SPECTRUMCYCLING, nullptr, nullptr));
    OK(api.CreateKeyboardEffect(USC_KEYBOARD_WAVE, &left, nullptr));
    OK(api.PluginCoreCreateMousepadEffect(USC_MOUSEPAD_BREATHING, &random, nullptr));
    OK(api.CreateMousepadEffect(USC_MOUSEPAD_SPECTRUMCYCLING, nullptr, nullptr));
    OK(api.CreateMousepadEffect(USC_MOUSEPAD_WAVE, &right, nullptr));
    OK(api.CreateKeypadEffect(USC_KEYPAD_BREATHING, &pair, nullptr));
    OK(api.CreateKeypadEffect(USC_KEYPAD_SPECTRUMCYCLING, nullptr, nullptr));
    OK(api.CreateKeypadEffect(USC_KEYPAD_WAVE, &left, nullptr));
    OK(api.CreateHeadsetEffect(USC_HEADSET_BREATHING, &red, nullptr));
    OK(api.CreateHeadsetEffect(USC_HEADSET_SPECTRUMCYCLING, nullptr, nullptr));

    USC_MouseStatic patch{USC_MOUSE_LOGO, red};
    USC_Guid id{};
    OK(api.CreateMouseEffect(USC_MOUSE_STATIC, &patch, &id));
    OK(api.CreateMouseEffect(USC_MOUSE_STATIC2, &red, nullptr));
    OK(api.SetEffect(id));
    OK(api.DeleteEffect(id));
    const uint32_t wheel = USC_MOUSE_WHEEL;
    OK(api.CreateMouseEffect(USC_NONE, &wheel, nullptr));
    OK(api.PluginCoreCreateMouseEffect(USC_MOUSE_BLINKING, &patch, nullptr));
    OK(api.CreateMouseEffect(USC_MOUSE_SPECTRUMCYCLING, &wheel, nullptr));
    OK(api.CreateMouseEffect(USC_MOUSE_SPECTRUMCYCLING, nullptr, nullptr));
    const uint32_t forward = USC_MOUSE_FRONT_TO_BACK, backward = USC_MOUSE_BACK_TO_FRONT;
    OK(api.CreateMouseEffect(USC_MOUSE_WAVE, &forward, nullptr));
    OK(api.CreateMouseEffect(USC_MOUSE_WAVE, &backward, nullptr));
    USC_MouseBreathing b{USC_MOUSE_BACKLIGHT, 1, red, 0xffffffff};
    OK(api.CreateMouseEffect(USC_MOUSE_BREATHING, &b, nullptr));
    b = {USC_MOUSE_ALL_LEDS, 2, red, 0xff0000};
    OK(api.CreateMouseEffect(USC_MOUSE_BREATHING, &b, nullptr));
    b = {USC_MOUSE_RIGHT_7, 3, 0xffffffff, 0xffffffff};
    OK(api.CreateMouseEffect(USC_MOUSE_BREATHING, &b, nullptr));

    const USC_Breathing bad{1, 0x1000000, red};
    EXPECT(api.CreateKeypadEffect(USC_KEYPAD_BREATHING, &bad, nullptr), 87);
    EXPECT(api.CreateKeyboardEffect(USC_KEYBOARD_BREATHING, nullptr, nullptr), 87);
    EXPECT(api.CreateMousepadEffect(USC_MOUSEPAD_WAVE, &forward, nullptr), 87);
    EXPECT(api.CreateMouseEffect(USC_MOUSE_WAVE, &right, nullptr), 87);
    EXPECT(api.CreateMouseEffect(USC_MOUSE_BREATHING, nullptr, nullptr), 87);
    b.type = 4;
    EXPECT(api.CreateMouseEffect(USC_MOUSE_BREATHING, &b, nullptr), 87);
    patch.led = 18;
    EXPECT(api.CreateMouseEffect(USC_MOUSE_STATIC, &patch, nullptr), 50);
    OK(api.UnInit());
}
