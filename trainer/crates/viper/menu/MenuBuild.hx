import haxe.macro.Context;
import haxe.macro.Expr;

/** Gives the movie's root (Haxe's boot clip) the two fields VIper calls, `viper_set` and `viper_hide`. */
class MenuBuild {
	public static macro function rootFields():Array<Field> {
		var fields = Context.getBuildFields();
		for (name in ["viper_set", "viper_hide"])
			fields.push({name: name, access: [APublic], kind: FVar(macro :Dynamic), pos: Context.currentPos()});
		return fields;
	}
}
