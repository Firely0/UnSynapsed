// Core entry points and the animation facade share the same effect encoder.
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
