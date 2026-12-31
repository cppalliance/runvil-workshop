# layout

Manages workbench docking zones, boot restoration, layout persistence, tab chrome, watermarks, and global keybinding dispatch. Concrete panels such as the workspace tree, editor, agent, and run views stay in their own feature areas without reverse imports from here. Lazy panels open through the panel registry so layout boot stays decoupled from feature chunks.
