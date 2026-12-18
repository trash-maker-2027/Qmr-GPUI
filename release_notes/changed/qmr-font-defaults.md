gpui: `Application::with_font_defaults` sets application font aliases and
SVG generic families. Register the bundled fonts with `TextSystem::add_fonts`
so text and SVG rendering can both use them.
