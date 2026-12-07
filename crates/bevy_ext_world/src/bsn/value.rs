//! Um valor lido do documento `.bsn`, inteiro.
//!
//! O `jackdaw_bsn::bsn_value_to_reflect` já constrói o componente a partir do
//! default do tipo e dos campos que o documento traz — um campo que falta vale
//! o que o default do tipo tem para ele. O que se fazia depois era deitar esse
//! valor fora e recomeçar: `T::default()` e `try_apply` do parcial. Com listas
//! isso estragava o documento: o `try_apply` de uma lista no Bevy é elemento a
//! elemento sobre os que já lá estavam, por isso uma lista vazia não fazia nada
//! e uma mais curta deixava ficar o rabo do default. Encontrado a 2026-11-24
//! com as listas de alturas das pontes (`rail_heights: []` voltava `[0.42, 1.0]`);
//! valia o mesmo para esvaziar ou encurtar uma lista no inspector de qualquer
//! definição. Fica-se pelo valor que o leitor construiu; só quando o parcial
//! não é um valor concreto do tipo é que se aplica à maneira antiga.

use bevy::reflect::{PartialReflect, Reflect};

/// O valor de tipo `T` que o leitor construiu a partir do documento.
pub fn from_document<T: Reflect + Default>(partial: Box<dyn PartialReflect>) -> Option<T> {
    match partial.try_take::<T>() {
        Ok(value) => Some(value),
        Err(partial) => {
            let mut out = T::default();
            out.try_apply(partial.as_ref()).ok()?;
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;

    use super::*;
    use bevy::prelude::*;
    use bevy::reflect::structs::DynamicStruct;
    use bevy::reflect::{Typed, TypeRegistry};
    use jackdaw_bsn::{BsnField, BsnStructData, BsnStructFields, BsnValue};

    #[derive(Component, Reflect, Clone, Debug, PartialEq)]
    #[reflect(Component, Default, Debug, Clone)]
    #[type_path = "bevy_ext_world::bsn::value::tests"]
    struct Probe {
        name: String,
        heights: Vec<f32>,
    }

    impl Default for Probe {
        fn default() -> Self {
            Self {
                name: "base".into(),
                heights: vec![0.42, 1.0],
            }
        }
    }

    fn registry() -> TypeRegistry {
        let mut registry = TypeRegistry::default();
        registry.register::<Probe>();
        registry
    }

    fn document(heights: BsnValue) -> BsnValue {
        BsnValue::Struct(BsnStructData {
            type_path: Probe::type_path().to_string(),
            fields: BsnStructFields(vec![
                BsnField {
                    name: "name".into(),
                    value: BsnValue::String("escrito".into()),
                },
                BsnField {
                    name: "heights".into(),
                    value: heights,
                },
            ]),
        })
    }

    fn read(value: &BsnValue) -> Probe {
        let registry = registry();
        from_document(
            jackdaw_bsn::bsn_value_to_reflect(value, TypeId::of::<Probe>(), &registry, None).expect("parcial"),
        )
        .expect("valor")
    }

    fn list(values: &[f32]) -> BsnValue {
        BsnValue::List(values.iter().map(|value| BsnValue::Float(f64::from(*value))).collect())
    }

    #[test]
    fn as_listas_vaziam_encolhem_e_crescem() {
        // Esvaziar: antes ficava o default inteiro.
        assert_eq!(read(&document(list(&[]))).heights, Vec::<f32>::new());
        // Encolher: antes ficava `[0.2, 1.0]`.
        assert_eq!(read(&document(list(&[0.2]))).heights, vec![0.2]);
        // Crescer e mudar.
        assert_eq!(read(&document(list(&[0.1, 0.2, 0.3]))).heights, vec![0.1, 0.2, 0.3]);
        // O nome vem do documento, não do default.
        assert_eq!(read(&document(list(&[]))).name, "escrito");
        // O que o documento não traz é o default do tipo.
        let bare = BsnValue::Type(Probe::type_path().to_string());
        assert_eq!(read(&bare), Probe::default());
    }

    #[test]
    fn um_parcial_que_nao_e_do_tipo_aplica_se_a_maneira_antiga() {
        // Um `DynamicStruct` não é um `Probe`: cai no `try_apply`.
        let mut dynamic = DynamicStruct::default();
        dynamic.set_represented_type(Some(<Probe as Typed>::type_info()));
        dynamic.insert("name", "dinamico".to_string());
        let boxed: Box<dyn PartialReflect> = Box::new(dynamic);
        let value = from_document::<Probe>(boxed).expect("valor");
        assert_eq!(value.name, "dinamico");
        assert_eq!(value.heights, Probe::default().heights);
    }

    /// De ponta a ponta, como o jogo lê `world/settings/*.bsn`: o emissor
    /// grava, o ficheiro volta a ler-se e a lista chega como foi escrita.
    #[test]
    fn as_definicoes_do_documento_chegam_como_foram_escritas() {
        let registry = registry();
        let written = Probe {
            name: "outra".into(),
            heights: vec![],
        };
        let patch = jackdaw_bsn::component_to_bsn_patch(written.as_partial_reflect(), &registry);
        let mut ast = jackdaw_bsn::SceneBsnAst::default();
        let entity = ast.create_entity_node(vec![patch]);
        ast.add_to_roots(entity);
        let dir = std::env::temp_dir().join(format!("bsn_value_lists_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp");
        let path = dir.join("probe.bsn");
        std::fs::write(&path, jackdaw_bsn::emit_scene(&ast)).expect("gravar");
        let (natives, _) = crate::bsn::settings::read_natives(&path).expect("ler");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crate::bsn::settings::native_values::<Probe>(&natives), vec![written]);
    }
}
