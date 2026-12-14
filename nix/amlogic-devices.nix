# Supported Amlogic devices shipped in CoreELEC-Amlogic-no (Linux 5.15, aarch64, OpenGL ES 3.2 Mali GPU).
# GPU mapping matches CoreELEC's libmali-overlay-setup:
#   g12a / sm1 / sc2 / s4 / s7 -> dvalin (Mali-G31)
#   g12b                       -> gondul-g12b (Mali-G52)
#   t7                         -> gondul (Mali-G52)
#   s5                         -> valhall-g57 (Mali-G57)
#   s6 / s7d                   -> valhall-g310 (Mali-G310)
let
  mkGroup = gpu: names: builtins.listToAttrs (map (name: {
    inherit name;
    value = {
      inherit gpu;
      dtb = "${name}.dtb";
    };
  }) names);
in
(mkGroup "dvalin" [
  "g12a_s905x2_2g"
  "g12a_s905x2_2g_1gbit"
  "g12a_s905x2_4g"
  "g12a_s905x2_4g_1gbit"
  "g12a_s905x2_beelink_gt1_mini"
  "g12a_s905x2_beelink_gt_mini_a"
  "g12a_s905x2_mecool_m8s_plus_t2"
  "g12a_s905y2_2g"
  "g12a_s905y2_4g"
  "g12a_s905y2_radxa_zero"
  "s4_s905w2_2g"
  "s4_s905w2_4g"
  "s4_s905y4_2g"
  "s4_s905y4_4g"
  "s4_s905y4_buzztv_hd5"
  "s4_s905y4_khadas_vim1s"
  "s7_s905y5_2g"
  "s7_s905y5_4g"
  "s7_s905y5_sei_900_hdplus"
  "sc2_s905x4_2g"
  "sc2_s905x4_2g_1gbit"
  "sc2_s905x4_4g"
  "sc2_s905x4_4g_1gbit"
  "sc2_s905x4_buzztv_u5_4g_1gbit"
  "sc2_s905x4_buzztv_x5"
  "sc2_s905x4_mecool_kt1"
  "sc2_s905x4_mecool_kt1_s2x"
  "sc2_s905x4_sei_smb_280"
  "sc2_s905x4_tanix_x4"
  "sc2_s905x4_tencent_aurora_6s"
  "sc2_s905x4_ugoos_am7"
  "sc2_s905x4_ugoos_x4"
  "sc2_s905x4_x96_x4_2g"
  "sc2_s905x4_x96_x4_2g_1gbit"
  "sc2_s905x4_x96_x4_4g"
  "sc2_s905x4_x96_x4_4g_1gbit"
  "sm1_s905d3_khadas_vim3l"
  "sm1_s905d3_libre_computer_solitude"
  "sm1_s905x3_2g"
  "sm1_s905x3_2g_1gbit"
  "sm1_s905x3_4g"
  "sm1_s905x3_4g_1gbit"
  "sm1_s905x3_bananapi_m2pro"
  "sm1_s905x3_bananapi_m5"
  "sm1_s905x3_beelink_gt1mini2"
  "sm1_s905x3_buzztv_xrs4500"
  "sm1_s905x3_gtcombo"
  "sm1_s905x3_magicsee_c500_pro_2g"
  "sm1_s905x3_magicsee_c500_pro_4g"
  "sm1_s905x3_mecool_k5"
  "sm1_s905x3_odroid_c4"
  "sm1_s905x3_starnet_apple_x3"
  "sm1_s905x3_tiger_1b"
  "sm1_s905x3_ugoos_x3_pro_4g_1gbit"
])
// (mkGroup "gondul-g12b" [
  "g12b_a311d_khadas_vim3"
  "g12b_a311d_libre_computer_alta"
  "g12b_a311d_radxa_zero2"
  "g12b_bananapi_m2s"
  "g12b_s922x_beelink_gs_king_x"
  "g12b_s922x_beelink_gt_king"
  "g12b_s922x_minix_u22xj"
  "g12b_s922x_minix_u22xj_max"
  "g12b_s922x_minix_u22xj_max_rev_a"
  "g12b_s922x_minix_u22xj_rev_a"
  "g12b_s922x_odroid_n2"
  "g12b_s922x_ugoos_am6"
  "g12b_s922x_ugoos_am6b"
  "g12b_s922z_amazon_2nd_gen_cube"
])
// (mkGroup "gondul" [
  "t7_a311d2_beelink_gt_king_ii"
  "t7_a311d2_khadas_vim4"
  "t7_pop1-g_amazon_3rd_gen_cube"
])
// (mkGroup "valhall-g57" [
  "s5_s928x_minix_u8k_ultra"
  "s5_s928x_tencent_aurora_5x"
  "s5_s928x_ugoos_am8"
  "s5_s928x_ugoos_sk1_8g"
  "s5_s928x_x96_x10"
])
// (mkGroup "valhall-g310" [
  "s6_s905x5_ugoos_am9"
  "s6_s905x5_ugoos_am9_pro"
  "s6_s905x5l_magentatv_one"
  "s7d_s905x5m_2g"
  "s7d_s905x5m_2g_1gbit"
  "s7d_s905x5m_4g"
  "s7d_s905x5m_4g_1gbit"
  "s7d_s905x5m_odroid_c5"
  "s7d_s905x5m_ugoos_sk4"
  "s7d_s905x5m_ugoos_x5m_pro"
  "s7d_s905x5m_xiaomi_3rd_gen"
])
