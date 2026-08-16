package app

import (
	"fmt"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

type Agency struct {
	Config config.Config
	Agents agent.Collection
	Rules  []agent.RuleSummary
	Skills *skills.Manager
	Usage  usage.Reader
}

func Load(configuration config.Config) (*Agency, error) {
	rules, err := agent.LoadRuleSources(configuration.RuleSources)
	if err != nil {
		return nil, err
	}
	ruleTargets, skillTargets := targets(configuration.Agents)
	agents, err := agent.Load(configuration.RuleSources, ruleTargets)
	if err != nil {
		return nil, err
	}
	skillManager, err := skills.LoadManager(configuration.SkillSources, skillTargets)
	if err != nil {
		return nil, err
	}
	return &Agency{
		Config: configuration,
		Agents: agents,
		Rules:  rules,
		Skills: skillManager,
		Usage:  usage.NewManager(),
	}, nil
}

func (agency *Agency) Reload() error {
	rules, err := agent.LoadRuleSources(agency.Config.RuleSources)
	if err != nil {
		return err
	}
	ruleTargets, _ := targets(agency.Config.Agents)
	agents, err := agent.Load(agency.Config.RuleSources, ruleTargets)
	if err != nil {
		return err
	}
	agency.Rules = rules
	agency.Agents = agents
	return agency.Skills.Reload()
}

func (agency *Agency) BeginRuleEdit(rule agent.RuleSummary) (*agent.RuleEdit, error) {
	ruleTargets, _ := targets(agency.Config.Agents)
	return agent.BeginRuleEdit(rule, agency.Config.RuleSources, ruleTargets)
}

func (agency *Agency) CompleteRuleEdit(edit *agent.RuleEdit) error {
	if _, err := edit.Commit(); err != nil {
		return err
	}
	if err := agency.Reload(); err != nil {
		rollbackErr := edit.Rollback()
		_ = agency.Reload()
		if rollbackErr != nil {
			return fmt.Errorf("reload after Rule edit: %w; rollback: %v", err, rollbackErr)
		}
		return fmt.Errorf("reload after Rule edit: %w", err)
	}
	return nil
}

func (agency *Agency) CancelRuleEdit(edit *agent.RuleEdit) error {
	if err := edit.Rollback(); err != nil {
		return err
	}
	return agency.Reload()
}

func targets(agents []config.Agent) ([]config.NamedPath, []config.NamedPath) {
	rules := make([]config.NamedPath, 0, len(agents))
	skills := make([]config.NamedPath, 0, len(agents))
	for _, configured := range agents {
		rules = append(rules, config.NamedPath{Name: configured.Name, Path: configured.RulePath})
		skills = append(skills, config.NamedPath{Name: configured.Name, Path: configured.SkillPath})
	}
	return rules, skills
}
