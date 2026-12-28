use super::*;

#[derive(Clone, Reflect)]
struct Cross {
    map: Map,
    visited: i32,
    returned: bool,
}

impl Game for Cross {
    const NAME: &str = "cross";
    type Command = f32;
    fn settings(settings: &mut Settings) {
        settings.bindings.axis("walk", ["a/d"]);
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")?, visited: 0, returned: false })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn controls(&self, controls: &Controls, commands: &mut Vec<f32>) {
        commands.push(controls.axis("walk"));
    }
    fn step(&mut self, step: &mut Step<f32>) {
        let world = &mut self.map.world;
        let id = world.find("player").unwrap();
        let p = &mut world.get_mut::<Transform>(id).unwrap().position;
        p.x += step.commands.iter().sum::<f32>() * 0.1;
        let at = *p;
        let x = at.x;
        if (x - 6.).abs() > 9.
            && let Some(MapCell::Grid(i, z)) = self.map.at(at)
            && self.map.is_live(&MapCell::Grid(i, z))
        {
            self.visited = i;
        }
        self.returned |= self.visited != 0 && (x - 6.).abs() <= 1.;
    }
    fn playtest(&self, bot: &mut Bot) {
        let world = &self.map.world;
        bot.player(world.find("player").unwrap(), world);
        bot.won(self.returned);
        bot.plan(Bot::visit_cells);
    }
}

#[test]
fn a_bot_chooses_a_connected_cell_and_comes_home_even_across_short_calls() -> Result {
    let folder = tempfile::tempdir()?;
    let assets = folder.path().join("assets");
    std::fs::create_dir_all(assets.join("maps"))?;
    std::fs::create_dir_all(assets.join("scenes/row"))?;
    std::fs::write(assets.join("maps/field.toml"), "cell=12\nnear=0\nahead=2\nalways=['base']\ncells='row/*'")?;
    std::fs::write(assets.join("scenes/base.toml"), "[entities.player]\nanchor={}\nat=[6,0,6]")?;
    for x in [-1, 0, 1, 3] {
        std::fs::write(
            assets.join(format!("scenes/row/{x}_0.toml")),
            format!("[entities.post{x}]\nat=[{},0,4]", x * 12 + 6),
        )?;
    }
    let run = |ms| -> Result<_> {
        let base = Base::open::<Cross>(folder.path())?;
        let mut game = Runner::<Cross>::begin(base, None, 17)?.host;
        let told = bot(&mut game, json!({"ticks": 900, "skill": "good"}), ms);
        let state = &game.session.state.game;
        assert!(state.returned && state.visited.abs() == 1, "{told}");
        Ok((game.session.tick, game.session.hash()))
    };
    assert_eq!(run(None)?, run(Some(1))?);
    Ok(())
}
