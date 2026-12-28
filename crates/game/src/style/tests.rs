use super::*;

#[test]
fn a_style_only_fills_blanks_and_never_changes_state() {
    let bare = Sky::default();
    assert_eq!(bare.styled(), bare);
    assert_eq!(bare.shutter(), 0.);
    let sky = Sky { style: Some(Style::Naturalistic), ..bare };
    let lit = sky.styled();
    assert_eq!(lit, lit.styled());
    assert_eq!(sky.tone, None);
    assert_eq!(lit.mood, Mood::Day);
    assert_eq!(lit.tone, Some(Tone::Agx));
    assert!(lit.air.is_some() && lit.occlusion > 0. && lit.bloom > 0.);
    assert_eq!(lit.shutter(), sky.shutter());
    assert!(lit.shutter() > 0. && lit.lamp_shadows.unwrap() > 0);
    for switch in [
        lit.bounce,
        lit.auto_lamps,
        lit.weathering,
        lit.water_contact,
        lit.foliage,
        lit.backdrop,
        lit.auto_exposure,
        lit.autofocus,
    ] {
        assert_eq!(switch, Some(true));
    }

    let own = Sky {
        reset: Some(vec![SkyField::Mood, SkyField::Tone, SkyField::Occlusion, SkyField::Air]),
        bounce: Some(false),
        lamp_shadows: Some(0),
        motion_blur: Some(0.),
        foliage: Some(false),
        ..sky
    };
    let shown = own.styled();
    assert_eq!((shown.mood, shown.air, shown.occlusion), (Mood::Studio, None, 0.));
    assert_eq!((shown.tone, shown.bloom, shown.auto_exposure), (None, 0., Some(false)));
    assert_eq!((shown.lamp_shadows, shown.bounce, shown.foliage), (Some(0), Some(false), Some(false)));
    assert_eq!(own.shutter(), 0.);
    assert_eq!(shown.shutter(), 0.);
}

#[test]
fn an_authored_grade_keeps_its_curve_colour_and_exposure() {
    let sky = Sky {
        style: Some(Style::Naturalistic),
        tone: Some(Tone::Log),
        lut: Some("sunset.cube".into()),
        exposure: -0.4,
        tint_dark: Some(agentengine_core::Color::WHITE),
        occlusion: 1.2,
        reset: Some(vec![SkyField::Occlusion]),
        ..Sky::new(Mood::Dusk)
    };
    let shown = sky.styled();
    assert_eq!(shown.tone, sky.tone);
    assert_eq!(shown.lut, sky.lut);
    assert_eq!(shown.tint_dark, sky.tint_dark);
    assert_eq!(shown.exposure, sky.exposure);
    assert_eq!(shown.auto_exposure, Some(false));
    assert_eq!((shown.contrast, shown.vignette, shown.saturation, shown.bloom), (None, None, 1., 0.));
    assert_eq!(shown.occlusion, 1.2);
    let own = Sky { tone: None, lut: None, glow: Some(0.2), contrast: Some(0.9), ..sky };
    assert_eq!((own.styled().bloom, own.styled().contrast), (0., Some(0.9)));
}

#[test]
fn the_same_style_keeps_its_grade_through_a_change_of_sky() {
    let sky = Sky { style: Some(Style::Naturalistic), ..Sky::default() };
    let shown = sky.styled();
    for mix in [Sky::between, Sky::time_lapse] {
        assert_eq!(mix(&sky, &sky, 0.), sky);
        assert_eq!(mix(&sky, &sky, 1.), sky);
        let half = mix(&sky, &sky, 0.5).styled();
        let from = Sky { saturation: 0.75, ..sky.clone() };
        let to = Sky { saturation: 1.25, ..sky.clone() };
        for by in [0.49, 0.5, 0.51] {
            assert!((mix(&from, &to, by).styled().saturation - (0.75 + 0.5 * by)).abs() < 1e-6);
        }
        assert_eq!(half.mood, shown.mood);
        assert_eq!((half.bloom, half.contrast, half.vignette), (shown.bloom, shown.contrast, shown.vignette));
    }
}

#[test]
fn a_change_of_weather_keeps_quality_even_when_the_style_supplied_the_mist() {
    let mut sky = Sky { style: Some(Style::Naturalistic), ..Sky::default() };
    let air = sky.styled().air.unwrap();
    let profile = Sky { air: Some(SkyAir { quality: crate::Detail::Low, ..SkyAir::default() }), ..sky.clone() };
    sky.use_quality_of(&profile);
    assert_eq!(sky.styled().air, Some(SkyAir { quality: crate::Detail::Low, ..air }));
    let profile = Sky {
        reset: Some(vec![SkyField::Air, SkyField::Smoothing, SkyField::ShadowQuality]),
        style: Some(Style::Naturalistic),
        ..Sky::default()
    };
    sky.use_quality_of(&profile);
    let shown = sky.styled();
    assert_eq!((shown.air, shown.smoothing, shown.shadow_quality), (None, None, ShadowQuality::Original));
    sky.use_quality_of(&profile);
    assert_eq!(sky.styled(), shown);
}
